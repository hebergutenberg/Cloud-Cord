//! Lets go of memory nothing needs, on a timer, so a view that was closed or a burst of work gives its memory back to
//! the system instead of keeping it until the next time something draws.

use super::Root;
use gpui::{App, Entity};
use std::time::{Duration, Instant};

/// How often the timer looks.
const PERIOD: Duration = Duration::from_secs(10);
/// The official message store (module 755364 `ChannelMessages.truncate`) shortens a channel that holds more than this
/// many messages to [`KEEP_MESSAGES`] once it is not the open one.
#[cfg(test)]
const MESSAGE_LIMIT: usize = dc_state::message_window::TRUNCATE_LIMIT;
#[cfg(test)]
const KEEP_MESSAGES: usize = dc_state::message_window::TRUNCATE_KEEP;

/// Initial delay after launch before recording the baseline draw count for the one-shot startup trim.
const STARTUP_BASELINE_DELAY: Duration = Duration::from_secs(3);
/// Interval between startup quietness checks (first check at 5 s, one retry at 7 s if still busy).
const STARTUP_TRIM_CHECK_STEP: Duration = Duration::from_secs(2);
const STARTUP_TRIM_MAX_CHECKS: usize = 2;

/// Starts the timer for `root`, for as long as the view exists.
pub(crate) fn start(root: &Entity<Root>, cx: &mut App) {
    let root = root.downgrade();
    cx.spawn(async move |cx| {
        let mut elapsed = Duration::ZERO;
        cx.background_executor().timer(STARTUP_BASELINE_DELAY).await;
        elapsed += STARTUP_BASELINE_DELAY;
        if root
            .update(cx, |root, _| {
                record_gpui_startup_baseline(root.idle_route())
            })
            .is_err()
        {
            return;
        }
        for _ in 0..STARTUP_TRIM_MAX_CHECKS {
            cx.background_executor()
                .timer(STARTUP_TRIM_CHECK_STEP)
                .await;
            elapsed += STARTUP_TRIM_CHECK_STEP;
            let Ok(trimmed) = root.update(cx, |root, cx| {
                trim_gpui_buffers_startup_if_quiet(Instant::now(), root.idle_route(), cx)
            }) else {
                return;
            };
            if trimmed {
                break;
            }
        }
        if let Some(remaining) = PERIOD.checked_sub(elapsed)
            && !remaining.is_zero()
        {
            cx.background_executor().timer(remaining).await;
        }
        loop {
            if root.update(cx, |root, cx| root.trim_memory(cx)).is_err() {
                break;
            }
            cx.background_executor().timer(PERIOD).await;
        }
    })
    .detach();
}

/// Combined cache threshold (28 MiB across decoded + encoded UI caches) where off-screen encoded eviction
/// switches to tighter limits instead of waiting for `Images` alone to exceed `ENCODED_BUDGET`.
const COMBINED_PRESSURE_BYTES: usize = 28 * 1024 * 1024;
const PRESSURE_ENCODED_BUDGET: usize = 4 * 1024 * 1024;
const PRESSURE_ENCODED_SOFT: usize = 2 * 1024 * 1024;
const PRESSURE_ENCODED_IDLE_MS: u64 = 10_000;
const PRESSURE_ENCODED_RECENT_MS: u64 = 8_000;
/// Maximum off-screen disk-cacheable encoded bytes kept for departed channels/routes right after switching routes.
const ROUTE_CHANGE_ENCODED_BUDGET: usize = 2 * 1024 * 1024;
/// Minimum bytes reclaimed by a route-change trim before waking the allocator heap trimmer.
const ROUTE_CHANGE_HEAP_TRIM_MIN_BYTES: usize = 1024 * 1024;
/// Delay before the one-shot post-paint follow-up trim releases images painted on the route just left.
const ROUTE_CHANGE_FOLLOWUP_DELAY: Duration = Duration::from_millis(250);
/// Minimum encoded byte size for thinning an on-screen (`protected`) static disk-backed image once its GPU atlas
/// tile is already resident (`hollow_ids()`).
const PROTECTED_THIN_MIN_BYTES: usize = 64 * 1024;
/// Shop pictures idle off-screen while the Shop is closed expire after 10s, their decoded copies with them (they come
/// back from the shop-art disk cache): leaving the Shop gives its memory back within one or two passes.
const SHOP_CLOSED_IDLE_MS: u64 = 10_000;
/// The emoji sheet's cells go once no surface drew one for this long (ours: three passes of the timer). Opening a
/// picker again reads them back from their disk pack in a few milliseconds.
const CELLS_IDLE_MS: u64 = 30_000;
/// Untracked disk-backed still images belonging to closed transient surfaces (sticker picker, Discover, Settings art,
/// Quests, Nitro, closed-channel embeds) expire after this long without access and reload from `img-cache` when revisited.
const CLOSED_SURFACE_IDLE_MS: u64 = 30_000;
const CLOSED_SURFACE_IDLE: Duration = Duration::from_millis(CLOSED_SURFACE_IDLE_MS);
/// Decoded atlas tiles belonging to closed transient surfaces (`discover`, `settings`, `quests`, `stickers`, `nitro`,
/// excluding tiny `app_icon:*` previews and active pins) are released from `image_cache` after this long away.
const CLOSED_SURFACE_ATLAS_IDLE: Duration = Duration::from_secs(60);
/// Untracked images still held with encoded bytes whose decoded asset (if laid out outside a clip and never painted)
/// can be cleared from GPUI's asset cache after this long without access.
const UNPAINTED_IDLE_MS: u64 = 15_000;
/// Duplicate raw `shop:*` and `discover:*` catalog JSON responses (already parsed into typed stores) are cleared once
/// the user has been off those routes for this long.
const CATALOG_JSON_IDLE: Duration = Duration::from_secs(60);
/// `gifs:trending-gifs` and the most recent `gifs:search:*` JSON responses stay warm across the 30 s UI-state trim
/// for instant picker re-open, evicting after 5 minutes idle or immediately under memory pressure / `HiddenAgain`.
const GIF_JSON_IDLE: Duration = Duration::from_secs(300);
const GIF_SEARCH_JSON_CAP: usize = 8;
const FETCHED_TOTAL_THRESHOLD: usize = 256;
const FETCHED_ACTIVITY_CAP: usize = 150;
const FETCHED_PINS_CAP: usize = 32;
/// Upper bound on visible users whose `profile:*` JSON is protected for active chat/row profile plugins
/// (`BannersEverywhere`, `UserMessagesPronouns`, `ShowBadgesInChat`).
const MAX_PLUGIN_PROFILES: usize = 256;

#[derive(Default)]
struct ProfileLru {
    seq: u64,
    order: std::collections::HashMap<String, u64>,
}

impl ProfileLru {
    fn touch(&mut self, key: &str) {
        self.seq = self.seq.saturating_add(1);
        self.order.insert(key.to_owned(), self.seq);
    }

    fn ensure_known(&mut self, key: &str) -> u64 {
        if let Some(&seen) = self.order.get(key) {
            return seen;
        }
        self.seq = self.seq.saturating_add(1);
        self.order.insert(key.to_owned(), self.seq);
        self.seq
    }
}

thread_local! {
    static SHOP_LEFT_AT: std::cell::Cell<Option<Instant>> = const { std::cell::Cell::new(None) };
    static DISCOVER_LEFT_AT: std::cell::Cell<Option<Instant>> = const { std::cell::Cell::new(None) };
    static STICKER_PICKER_LEFT_AT: std::cell::Cell<Option<Instant>> = const { std::cell::Cell::new(None) };
    static GIF_PICKER_LEFT_AT: std::cell::Cell<Option<Instant>> = const { std::cell::Cell::new(None) };
    static GIF_JSON_LEFT_AT: std::cell::Cell<Option<Instant>> = const { std::cell::Cell::new(None) };
    static DISCOVER_ATLAS_LEFT_AT: std::cell::Cell<Option<Instant>> = const { std::cell::Cell::new(None) };
    static SETTINGS_ATLAS_LEFT_AT: std::cell::Cell<Option<Instant>> = const { std::cell::Cell::new(None) };
    static QUESTS_ATLAS_LEFT_AT: std::cell::Cell<Option<Instant>> = const { std::cell::Cell::new(None) };
    static STICKERS_ATLAS_LEFT_AT: std::cell::Cell<Option<Instant>> = const { std::cell::Cell::new(None) };
    static NITRO_ATLAS_LEFT_AT: std::cell::Cell<Option<Instant>> = const { std::cell::Cell::new(None) };
    static PROFILE_LRU: std::cell::RefCell<ProfileLru> = std::cell::RefCell::new(ProfileLru::default());
    static GIF_SEARCH_LRU: std::cell::RefCell<ProfileLru> = std::cell::RefCell::new(ProfileLru::default());
    static ROUTE_TRIM_GEN: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Records recent use/arrival of a `profile:*` key in `Root::fetched` for LRU eviction.
pub(super) fn touch_profile_key(key: &str) {
    if key.starts_with("profile:") {
        PROFILE_LRU.with(|lru| lru.borrow_mut().touch(key));
    }
}

/// Records recent use/arrival of a `gifs:search:*` key in `Root::fetched` for LRU retention across short picker closes.
pub(super) fn touch_gif_search_key(key: &str) {
    if key.starts_with("gifs:search:") {
        GIF_SEARCH_LRU.with(|lru| lru.borrow_mut().touch(key));
    }
}

/// Whether drawn pictures give up their encoded bytes once the atlas holds them (a perf run can measure without it:
/// `CLOUDCORD_PERF_LEGACY=thin`).
fn thins_drawn() -> bool {
    #[cfg(feature = "capture")]
    if crate::perf::legacy("thin") {
        return false;
    }
    true
}

fn is_animated_media_url(url: &str) -> bool {
    if crate::net::is_shop_animated_url(url) {
        return true;
    }
    let (path, rest) = match url.split_once('?') {
        Some((p, q)) => (p, q),
        None => (url.split('#').next().unwrap_or(url), ""),
    };
    let lower_path = path.to_ascii_lowercase();
    if lower_path.ends_with(".gif")
        || lower_path.ends_with(".gifv")
        || lower_path.ends_with(".apng")
        || lower_path.ends_with(".avif")
    {
        return true;
    }
    let query = rest.split('#').next().unwrap_or(rest).to_ascii_lowercase();
    query.split('&').any(|pair| {
        pair == "animated=true"
            || pair == "format=gif"
            || pair == "format=apng"
            || pair == "format=avif"
    })
}

/// The pictures that may be kept without their encoded bytes while the atlas holds them: pure `img()` stills whose
/// bytes are not needed for animation streaming or palette extraction (`thin_drawn` also rejects animated image bytes),
/// read back from the disk cache by their address.
fn thinnable_with_disk_cache(key: &str, url: &str, disk_cache_enabled: bool) -> bool {
    if !disk_cache_enabled {
        return false;
    }
    // The gradient's picture and the Wumpus clip are read from their bytes.
    if key == super::nitro::home::BACKGROUND_KEY || key == "nitro-home:wumpus" {
        return false;
    }
    if is_animated_media_url(url) {
        return false;
    }
    if key.starts_with("shop:img:") {
        return !url.starts_with("data:") && !url.starts_with("file:");
    }
    let static_still = key.starts_with("nitro-art:")
        || key.starts_with("nitro-home:")
        || key.starts_with("sticker:")
        || key == "video-background:upsell-art"
        || key.starts_with("attachment:")
        || key.starts_with("embed:")
        || key.starts_with("lightbox:stage:")
        || key.starts_with("lightbox:original:")
        || key.starts_with("guild-banner:")
        || key.starts_with("banner:")
        || (key.starts_with("discover:img:")
            && (url.contains("/discovery-splashes/") || url.contains("/icons/")))
        || (key.starts_with("https://")
            && key == url
            && (url.contains("/assets/content/") || url.contains("/promotions/premium-marketing/")));
    static_still && crate::net::disk_cacheable_raw_image_kind(key, url)
}

#[cfg(test)]
fn thinnable(key: &str, url: &str) -> bool {
    thinnable_with_disk_cache(key, url, crate::ui::start_cache::enabled())
}

/// Decides whether one hollow (GPU-atlas-resident) image may drop its raw encoded bytes.
/// Off-screen entries use `thinnable_with_disk_cache`; on-screen (`protected`) static disk-backed stills
/// are also thinned when `bytes_len >= PROTECTED_THIN_MIN_BYTES`, except while shown inside an open lightbox.
#[allow(clippy::too_many_arguments)]
fn thinnable_entry(
    key: &str,
    url: &str,
    id: u64,
    bytes_len: usize,
    protected: &std::collections::HashSet<u64>,
    lightbox_open: bool,
    lightbox_active_key: Option<&str>,
    disk_cache_enabled: bool,
) -> bool {
    if !thinnable_with_disk_cache(key, url, disk_cache_enabled) {
        return false;
    }
    if protected.contains(&id) {
        if bytes_len < PROTECTED_THIN_MIN_BYTES {
            return false;
        }
        if lightbox_open
            && (key.starts_with("lightbox:stage:")
                || key.starts_with("lightbox:original:")
                || lightbox_active_key == Some(key))
        {
            return false;
        }
    }
    true
}

#[derive(Clone, Copy, Default)]
struct OpenSurfaces {
    shop: bool,
    stickers: bool,
    discover: bool,
    settings: bool,
    quests: bool,
    nitro: bool,
    profile: bool,
    lightbox: bool,
}

#[derive(Clone, Copy)]
struct OpenChannelMedia<'a> {
    embed_messages: &'a std::collections::HashSet<dc_state::Id>,
    attachments: &'a std::collections::HashSet<dc_state::Id>,
}

fn embed_message_id(key: &str) -> Option<dc_state::Id> {
    key.strip_prefix("embed:")?
        .split(':')
        .next()?
        .parse::<dc_state::Id>()
        .ok()
}

fn attachment_key_id(key: &str) -> Option<dc_state::Id> {
    key.strip_prefix("attachment:")?
        .parse::<dc_state::Id>()
        .ok()
}

fn closed_surface_evictable(
    key: &str,
    url: &str,
    open: OpenSurfaces,
    open_media: Option<OpenChannelMedia<'_>>,
) -> bool {
    if key == super::nitro::home::BACKGROUND_KEY
        || key == "nitro-home:wumpus"
        || key == super::quests::HERO_VIDEO_KEY
    {
        return false;
    }
    let settings_art = key.starts_with("app_icon:")
        || key == "video-background:upsell-art"
        || key == "overlay_nux_first"
        || key == "overlay_nux_settings"
        || key.starts_with("language-flag:")
        || key == "theme_upsell_banner";
    let closed_channel_embed = open_media.is_some_and(|media| {
        embed_message_id(key).is_some_and(|message_id| !media.embed_messages.contains(&message_id))
    });
    let closed_channel_attachment = open_media.is_some_and(|media| {
        attachment_key_id(key)
            .is_some_and(|attachment_id| !media.attachments.contains(&attachment_id))
    });
    let closed_lightbox = !open.lightbox
        && (key.starts_with("lightbox:original:") || key.starts_with("lightbox:stage:"));
    (!open.stickers && key.starts_with("sticker:"))
        || (!open.discover && key.starts_with("discover:img:"))
        || (!open.settings && settings_art)
        || (!open.settings && !open.profile && key.starts_with("connection-icon:"))
        || (!open.quests && (key.starts_with("quest-reward:") || key.starts_with("quests:")))
        || (!open.nitro && (key.starts_with("nitro-art:") || key.starts_with("nitro-home:")))
        || (!open.nitro
            && !open.quests
            && !open.settings
            && key.starts_with("https://")
            && key == url
            && (url.contains("/assets/content/") || url.contains("/promotions/premium-marketing/")))
        || closed_lightbox
        || closed_channel_embed
        || closed_channel_attachment
}

fn closed_surface_atlas_evictable(key: &str, url: &str, open_or_recent: OpenSurfaces) -> bool {
    // Keep tiny `app_icon:*` previews warm in the atlas so reopening Settings never flashes a draw miss.
    if key.starts_with("app_icon:") {
        return false;
    }
    closed_surface_evictable(key, url, open_or_recent, None)
}

fn closed_surface_encoded_evictable(
    key: &str,
    url: &str,
    open: OpenSurfaces,
    open_media: OpenChannelMedia<'_>,
    immediate_hidden: bool,
    disk_cache_enabled: bool,
) -> bool {
    // On immediate `Reason::Hidden` eviction (after `release_not_drawn` drops off-screen atlas handles),
    // keep tiny `app_icon:*` previews warm while reclaiming off-route disk-cacheable `shop:img:*` and
    // transient page art immediately.
    if immediate_hidden && key.starts_with("app_icon:") {
        return false;
    }
    let matched = closed_surface_evictable(key, url, open, Some(open_media))
        || (immediate_hidden && !open.shop && key.starts_with("shop:img:"));
    matched && disk_cache_enabled && crate::net::disk_cacheable_raw_image_kind(key, url)
}

fn route_change_encoded_evictable(
    key: &str,
    url: &str,
    open: OpenSurfaces,
    open_media: OpenChannelMedia<'_>,
    disk_cache_enabled: bool,
) -> bool {
    if !disk_cache_enabled {
        return false;
    }
    if !open.shop
        && key.starts_with("shop:img:")
        && !url.starts_with("data:")
        && !url.starts_with("file:")
    {
        return true;
    }
    if !crate::net::disk_cacheable_raw_image_kind(key, url) {
        return false;
    }
    let departed_attachment = attachment_key_id(key)
        .is_some_and(|attachment_id| !open_media.attachments.contains(&attachment_id));
    let departed_embed = embed_message_id(key)
        .is_some_and(|message_id| !open_media.embed_messages.contains(&message_id));
    let closed_lightbox = !open.lightbox
        && (key.starts_with("lightbox:original:") || key.starts_with("lightbox:stage:"));
    let departed_route_art = (!open.discover && key.starts_with("discover:img:"))
        || (!open.quests && (key.starts_with("quest-reward:") || key.starts_with("quests:")))
        || (!open.nitro
            && (key.starts_with("nitro-art:") || key.starts_with("nitro-home:"))
            && key != super::nitro::home::BACKGROUND_KEY
            && key != "nitro-home:wumpus");
    departed_attachment || departed_embed || closed_lightbox || departed_route_art
}

fn evict_route_change_encoded_in(
    images: &mut super::image_retry::Images,
    requested: &mut std::collections::HashSet<String>,
    open_surfaces: OpenSurfaces,
    open_media: OpenChannelMedia<'_>,
    protected: &std::collections::HashSet<u64>,
    budget: usize,
    disk_cache_enabled: bool,
) -> (Vec<String>, usize) {
    let before = images.encoded_bytes();
    let dropped = images.evict_matching_to_budget(protected, budget, |key, url| {
        route_change_encoded_evictable(key, url, open_surfaces, open_media, disk_cache_enabled)
    });
    for key in &dropped {
        requested.remove(key);
    }
    let freed = before.saturating_sub(images.encoded_bytes());
    (dropped, freed)
}

#[allow(clippy::too_many_arguments)]
fn evict_closed_surface_encoded_in(
    images: &mut super::image_retry::Images,
    requested: &mut std::collections::HashSet<String>,
    now_ms: u64,
    min_idle_ms: u64,
    open_surfaces: OpenSurfaces,
    open_media: OpenChannelMedia<'_>,
    protected: &std::collections::HashSet<u64>,
    tracked: &std::collections::HashSet<u64>,
    disk_cache_enabled: bool,
) -> Vec<String> {
    let mut skip_surface = protected.clone();
    skip_surface.extend(tracked.iter().copied());
    let immediate_hidden = min_idle_ms == 0;
    let surface_dropped =
        images.evict_matching_idle(now_ms, min_idle_ms, &skip_surface, |key, url| {
            closed_surface_encoded_evictable(
                key,
                url,
                open_surfaces,
                open_media,
                immediate_hidden,
                disk_cache_enabled,
            )
        });
    for key in &surface_dropped {
        requested.remove(key);
    }
    surface_dropped
}

fn elapsed_off_route(
    slot: &'static std::thread::LocalKey<std::cell::Cell<Option<Instant>>>,
    active: bool,
    now: Instant,
    idle: Duration,
) -> bool {
    if active {
        slot.set(None);
        return false;
    }
    match slot.get() {
        Some(left) => now.saturating_duration_since(left) >= idle,
        None => {
            slot.set(Some(now));
            false
        }
    }
}

/// Keeps the newest [`KEEP_MESSAGES`] of a list that is over [`MESSAGE_LIMIT`], oldest first as the store keeps them.
/// Whether it shortened the list.
#[cfg(test)]
fn keep_newest<T>(messages: &mut Vec<T>) -> bool {
    if messages.len() <= MESSAGE_LIMIT {
        return false;
    }
    messages.drain(..messages.len() - KEEP_MESSAGES);
    true
}

impl Root {
    fn combined_media_bytes(&self) -> usize {
        super::image_cache::used_bytes()
            + self.images.encoded_bytes()
            + self.gif_tiles.borrow().decoded_used()
            + self.member_avatars.borrow().tracked_bytes()
            + self.nameplates.borrow().perf_size().bytes
            + {
                let pe = self.profile_effects.borrow();
                pe.decoded_bytes() + pe.encoded_bytes()
            }
            + {
                let sp = self.sticker_ui.player.borrow();
                sp.total_bytes() + sp.encoded_bytes()
            }
    }

    /// Releases what the surfaces hold that no view is using.
    fn trim_memory(&mut self, cx: &mut gpui::App) {
        let empty = std::collections::HashSet::new();
        self.trim_memory_with(false, &empty, cx);
        self.release_idle_paused_videos(false, cx);
        let now = Instant::now();
        // A shown call or stream picture is not idle: trimming the frame buffers under it costs its next frames.
        if !self.video_showing(now) {
            trim_gpui_buffers_if_idle(now, self.idle_route(), cx);
        }
        self.update_power_mode(cx);
    }

    fn idle_route(&self) -> IdleRoute {
        IdleRoute {
            guild: self.guild,
            channel: self.channel,
            shop: self.shop_active(),
            discover: self.discover_active(),
            quests: self.quests_active(),
            nitro: self.nitro_open && self.guild.is_none() && self.channel.is_none(),
            settings: self.settings.is_some(),
        }
    }

    /// Collects the image ids currently pinned by painted images, animated tiles, member avatar composites,
    /// visible static nameplates, the open GIF picker, and active stickers.
    pub(super) fn protected_image_ids(&self) -> std::collections::HashSet<u64> {
        let mut protected = super::image_cache::protected_ids();
        protected.extend(self.gif_tiles.borrow().active_image_ids());
        protected.extend(self.member_avatars.borrow().active_image_ids());
        for sku in self.nameplates.borrow().active_skus() {
            if let Some(image_id) = self.images.peek_id(&format!("nameplate:{sku}")) {
                protected.insert(image_id);
            }
        }
        let chat_gifs_open = self
            .picker
            .as_ref()
            .is_some_and(|picker| picker.tab == super::picker::Tab::Gifs);
        let chat_shown = self.gifs.as_ref().map(|gifs| gifs.shown.borrow());
        let crop_shown = self
            .image_crop
            .gif_picker()
            .map(|gifs| gifs.shown.borrow());
        protected.extend(active_gif_picker_shown_ids(
            chat_gifs_open,
            chat_shown.as_deref(),
            crop_shown.as_deref(),
            |key| self.images.peek_id(key),
        ));
        for sticker_id in self.sticker_ui.player.borrow().active_sticker_ids() {
            if let Some(image_id) = self.images.peek_id(&super::stickers::art_key(sticker_id)) {
                protected.insert(image_id);
            }
        }
        protected
    }

    /// The timer's pass with the encoded pictures held to their pressure budgets, clearing unshown server-recoverable
    /// channels, enforcing [`dc_state::StoreBudget::CRITICAL`] (including partial 50-message trims for closed channels
    /// holding unsent/ephemeral/logged messages), and applying LRU profile retention prioritizing `shown_users()`.
    /// `extra_protected` carries image ids snapshotted before a release stage cleared decoded/composite tables.
    pub(super) fn trim_memory_under_pressure(
        &mut self,
        extra_protected: &std::collections::HashSet<u64>,
        cx: &mut gpui::App,
    ) {
        self.clear_unshown_channels();
        self.trim_memory_with(true, extra_protected, cx);
    }

    fn trim_memory_with(
        &mut self,
        pressure: bool,
        extra_protected: &std::collections::HashSet<u64>,
        cx: &mut gpui::App,
    ) {
        let now = Instant::now();
        super::image_cache::sync_painted();
        self.sticker_ui.player.borrow_mut().trim_idle(now);
        self.profile_effects.borrow_mut().trim_idle(now);
        super::lottie_icon::trim_idle(now, cx);
        let mut protected = self.protected_image_ids();
        protected.extend(extra_protected.iter().copied());
        let shop_idle = (!self.shop_active()).then_some(SHOP_CLOSED_IDLE_MS);
        // The Shop pictures' ids, to drop their decoded copies too once they leave memory.
        let shop_ids: std::collections::HashMap<String, u64> = if shop_idle.is_some() {
            self.images
                .keys_with_url(|_| true)
                .into_iter()
                .filter(|key| key.starts_with("shop:img:"))
                .filter_map(|key| self.images.peek_id(&key).map(|id| (key, id)))
                .collect()
        } else {
            std::collections::HashMap::new()
        };
        let under_pressure = pressure || self.combined_media_bytes() > COMBINED_PRESSURE_BYTES;
        let dropped = if under_pressure {
            self.images.evict_with_shop_idle(
                super::image_retry::now_ms(),
                &protected,
                PRESSURE_ENCODED_BUDGET,
                PRESSURE_ENCODED_SOFT,
                PRESSURE_ENCODED_IDLE_MS,
                PRESSURE_ENCODED_RECENT_MS,
                shop_idle,
            )
        } else {
            self.images.evict_with_shop_idle(
                super::image_retry::now_ms(),
                &protected,
                super::image_retry::ENCODED_BUDGET,
                super::image_retry::ENCODED_SOFT_BUDGET,
                super::image_retry::ENCODED_IDLE_MS,
                super::image_retry::ENCODED_RECENT_MS,
                shop_idle,
            )
        };
        let released: std::collections::HashSet<u64> = dropped
            .iter()
            .filter_map(|key| shop_ids.get(key).copied())
            .collect();
        if !released.is_empty() {
            super::image_cache::release(&released, cx);
        }
        for key in dropped {
            #[cfg(feature = "capture")]
            if crate::net::is_picker_image(&key) {
                super::gif_tiles::losses::bump(&super::gif_tiles::losses::EVICTED_PICKER);
            }
            self.requested.remove(&key);
        }
        if thins_drawn() {
            let hollow = super::image_cache::hollow_ids();
            if !hollow.is_empty() {
                let lightbox_open = self.lightbox.is_some();
                let lightbox_active_key = self
                    .lightbox
                    .as_ref()
                    .and_then(|open| open.items.get(open.index))
                    .map(|item| item.key.clone());
                let disk_cache_enabled = crate::ui::start_cache::enabled();
                let before_thin = self.images.encoded_bytes();
                for thin in self.images.thin_drawn_if(&hollow, |key, url, id, bytes_len| {
                    thinnable_entry(
                        key,
                        url,
                        id,
                        bytes_len,
                        &protected,
                        lightbox_open,
                        lightbox_active_key.as_deref(),
                        disk_cache_enabled,
                    )
                }) {
                    super::image_cache::thin(&thin);
                }
                if before_thin.saturating_sub(self.images.encoded_bytes())
                    >= ROUTE_CHANGE_HEAP_TRIM_MIN_BYTES
                {
                    crate::heap_trim::wake();
                }
            }
        }
        let mut tracked = super::image_cache::tracked_ids();
        let cells_shown = self.picker.is_some()
            || self.autocomplete.open.is_some()
            || self.inventory_popout_is_open();
        let now_ms = super::image_retry::now_ms();
        if !cells_shown
            && self.images.has_idle_cells(now_ms, CELLS_IDLE_MS)
            && crate::net::emoji_cell_packs_kept()
            && self
                .images
                .drop_idle_cells(now_ms, CELLS_IDLE_MS, &tracked)
        {
            // The next surface to draw a cell asks for the sheet again, which reads the cells' pack.
            self.requested.remove("emoji-sheet");
        }
        let open_surfaces = self.open_surfaces();
        let stickers_shown = open_surfaces.stickers;
        let shop_open = open_surfaces.shop;
        let discover_open = open_surfaces.discover;
        let settings_open = open_surfaces.settings;
        let quests_open = open_surfaces.quests;
        let nitro_open = open_surfaces.nitro;
        let profile_open = open_surfaces.profile;
        let stickers_atlas_due = elapsed_off_route(
            &STICKERS_ATLAS_LEFT_AT,
            stickers_shown,
            now,
            CLOSED_SURFACE_ATLAS_IDLE,
        );
        let discover_atlas_due = elapsed_off_route(
            &DISCOVER_ATLAS_LEFT_AT,
            discover_open,
            now,
            CLOSED_SURFACE_ATLAS_IDLE,
        );
        let settings_atlas_due = elapsed_off_route(
            &SETTINGS_ATLAS_LEFT_AT,
            settings_open,
            now,
            CLOSED_SURFACE_ATLAS_IDLE,
        );
        let quests_atlas_due = elapsed_off_route(
            &QUESTS_ATLAS_LEFT_AT,
            quests_open,
            now,
            CLOSED_SURFACE_ATLAS_IDLE,
        );
        let nitro_atlas_due = elapsed_off_route(
            &NITRO_ATLAS_LEFT_AT,
            nitro_open,
            now,
            CLOSED_SURFACE_ATLAS_IDLE,
        );
        if stickers_atlas_due
            || discover_atlas_due
            || settings_atlas_due
            || quests_atlas_due
            || nitro_atlas_due
        {
            let open_or_recent = OpenSurfaces {
                shop: true,
                stickers: !stickers_atlas_due,
                discover: !discover_atlas_due,
                settings: !settings_atlas_due,
                quests: !quests_atlas_due,
                nitro: !nitro_atlas_due,
                profile: profile_open,
                lightbox: open_surfaces.lightbox,
            };
            let surface_atlas_ids =
                self.images
                    .tracked_ids_matching(&tracked, &protected, |key, url| {
                        closed_surface_atlas_evictable(key, url, open_or_recent)
                            && crate::net::disk_cacheable_raw_image(key, url)
                    });
            if !surface_atlas_ids.is_empty() {
                super::image_cache::release(&surface_atlas_ids, cx);
                tracked.retain(|id| !surface_atlas_ids.contains(id));
            }
        }
        self.evict_closed_surface_encoded(now_ms, CLOSED_SURFACE_IDLE_MS, &protected, &tracked);
        let mut gone = self.images.take_gone_ids();
        gone.extend(self.images.take_stale_unpainted_ids(
            now_ms,
            UNPAINTED_IDLE_MS,
            &tracked,
            &protected,
        ));
        if !gone.is_empty() {
            super::image_cache::forget_unpainted(&gone, cx);
        }
        let sticker_picker_open = self
            .picker
            .as_ref()
            .is_some_and(|picker| picker.tab == super::picker::Tab::Stickers);
        let gif_picker_open = is_gif_picker_open(
            self.picker
                .as_ref()
                .is_some_and(|picker| picker.tab == super::picker::Tab::Gifs),
            self.image_crop.gif_picker_open(),
        );
        if (!sticker_picker_open && pressure)
            || elapsed_off_route(
                &STICKER_PICKER_LEFT_AT,
                sticker_picker_open,
                now,
                CLOSED_SURFACE_IDLE,
            )
        {
            self.sticker_ui.clear_picker();
        }
        let drop_gif_ui = (!gif_picker_open && pressure)
            || elapsed_off_route(
                &GIF_PICKER_LEFT_AT,
                gif_picker_open,
                now,
                CLOSED_SURFACE_IDLE,
            );
        let drop_gif_json = (!gif_picker_open && pressure)
            || elapsed_off_route(&GIF_JSON_LEFT_AT, gif_picker_open, now, GIF_JSON_IDLE);
        if drop_gif_ui {
            self.gifs = None;
        }
        if drop_gif_json {
            GIF_SEARCH_LRU.with(|lru| {
                prune_idle_gif_search_json(&mut self.fetched, &mut lru.borrow_mut(), false, 0);
            });
        } else if drop_gif_ui {
            GIF_SEARCH_LRU.with(|lru| {
                prune_idle_gif_search_json(
                    &mut self.fetched,
                    &mut lru.borrow_mut(),
                    true,
                    GIF_SEARCH_JSON_CAP,
                );
            });
        }
        let can_drop_shop = !shop_open
            && self.shop.modal.is_none()
            && self.shop.checkout.is_none()
            && self.shop.fiat_checkout.is_none()
            && self.shop_product_embed_preview.is_none();
        let drop_shop_json = (can_drop_shop && pressure)
            || elapsed_off_route(&SHOP_LEFT_AT, !can_drop_shop, now, CATALOG_JSON_IDLE);
        let drop_discover_json = (!discover_open && pressure)
            || elapsed_off_route(&DISCOVER_LEFT_AT, discover_open, now, CATALOG_JSON_IDLE);
        if drop_shop_json {
            let mut keep_skus = std::collections::HashSet::new();
            if !self.shop.products.is_empty() {
                keep_skus.extend(self.shop.wishlist.iter().cloned());
                for (key, value) in &self.fetched {
                    if key.starts_with("profile-wishlist:") {
                        for (sku, _) in super::dm_profile::wishlist_entries(value) {
                            keep_skus.insert(sku);
                        }
                    }
                }
            }
            self.shop.release_idle_catalog(&keep_skus);
        }
        if drop_discover_json {
            self.discover.release_idle_catalog();
        }
        if drop_shop_json || drop_discover_json {
            prune_idle_catalog_json(
                &mut self.fetched,
                &mut self.requested,
                drop_shop_json,
                drop_discover_json,
            );
        }
        self.prune_inactive_member_lists();
        let budget = if pressure {
            dc_state::StoreBudget::CRITICAL
        } else {
            dc_state::StoreBudget::NORMAL
        };
        let pins = self.build_store_pins();
        self.stores.enforce_budget(&budget, &pins);
        PROFILE_LRU.with(|lru| {
            prune_profiles_lru(
                &mut self.fetched,
                &mut self.requested,
                &mut lru.borrow_mut(),
                &pins.protected_users,
                budget.max_profiles,
            );
        });
        self.prune_ephemeral_fetched();
        self.images.shrink_sparse();
        super::image_retry::shrink_map_if_sparse(&mut self.fetched);
        super::image_retry::shrink_set_if_sparse(&mut self.requested);
    }

    fn open_surfaces(&self) -> OpenSurfaces {
        let stickers = self
            .picker
            .as_ref()
            .is_some_and(|picker| picker.tab == super::picker::Tab::Stickers)
            || self.autocomplete.open.is_some()
            || self.sticker_popout.is_some();
        OpenSurfaces {
            shop: self.shop_active(),
            stickers,
            discover: self.discover_active(),
            settings: self.settings.is_some(),
            quests: self.quests_active(),
            nitro: self.nitro_open && self.guild.is_none() && self.channel.is_none(),
            profile: self.profile.is_some() || self.full_profile.is_some(),
            lightbox: self.lightbox.is_some(),
        }
    }

    fn collect_open_channel_media(
        &self,
    ) -> (
        std::collections::HashSet<dc_state::Id>,
        std::collections::HashSet<dc_state::Id>,
    ) {
        let mut open_embed_messages = std::collections::HashSet::new();
        let mut open_attachments = std::collections::HashSet::new();
        for channel in self.pinned_channel_set() {
            if let Some(messages) = self.stores.messages.get(&channel) {
                for message in messages {
                    open_embed_messages.insert(message.id);
                    for attachment in &message.attachments {
                        open_attachments.insert(attachment.id);
                    }
                    if let Some(copy) = message.forwarded_copy() {
                        for attachment in &copy.attachments {
                            open_attachments.insert(attachment.id);
                        }
                    }
                }
            }
        }
        (open_embed_messages, open_attachments)
    }

    /// Synchronous encoded-only trim invoked directly inside `select()` when switching channels
    /// (where no `&mut App` is threaded through). Releases departed-channel disk-cacheable encoded
    /// bytes above [`ROUTE_CHANGE_ENCODED_BUDGET`] and prunes stale inactive `MemberList` caches.
    pub(in crate::ui) fn trim_offscreen_encoded_on_route_change(&mut self) {
        super::image_cache::sync_painted();
        let protected = self.protected_image_ids();
        let open_surfaces = self.open_surfaces();
        let disk_cache_enabled = crate::ui::start_cache::enabled();
        let (open_embed_messages, open_attachments) = self.collect_open_channel_media();
        let open_media = OpenChannelMedia {
            embed_messages: &open_embed_messages,
            attachments: &open_attachments,
        };
        let (dropped, freed) = evict_route_change_encoded_in(
            &mut self.images,
            &mut self.requested,
            open_surfaces,
            open_media,
            &protected,
            ROUTE_CHANGE_ENCODED_BUDGET,
            disk_cache_enabled,
        );
        if !dropped.is_empty() {
            self.images.shrink_sparse();
            super::image_retry::shrink_set_if_sparse(&mut self.requested);
        }
        if self.stores.member_lists.list_count() > 1 {
            self.prune_inactive_member_lists();
        }
        if freed >= ROUTE_CHANGE_HEAP_TRIM_MIN_BYTES {
            crate::heap_trim::wake();
        }
    }

    /// Immediate route/channel-switch trim: evicts off-screen disk-cacheable encoded bytes belonging
    /// to departed channels/routes down to [`ROUTE_CHANGE_ENCODED_BUDGET`], releases off-screen Shop
    /// decoded atlas tiles right when leaving Shop, prunes stale member lists, and wakes `heap_trim`
    /// when at least 1 MiB was freed. Schedules one coalesced post-paint follow-up pass when painted
    /// images from the previous route are still marked `protected` prior to the new route's paint.
    pub(in crate::ui) fn trim_offscreen_on_route_change(&mut self, cx: &mut gpui::App) {
        self.trim_offscreen_on_route_change_pass(true, cx);
    }

    fn trim_offscreen_on_route_change_pass(&mut self, schedule_followup: bool, cx: &mut gpui::App) {
        super::image_cache::sync_painted();
        let protected = self.protected_image_ids();
        let open_surfaces = self.open_surfaces();
        let disk_cache_enabled = crate::ui::start_cache::enabled();
        let before_pixels = super::image_cache::pixels_size().bytes;
        if !open_surfaces.shop {
            let tracked = super::image_cache::tracked_ids();
            let shop_atlas_ids =
                self.images
                    .tracked_ids_matching(&tracked, &protected, |key, url| {
                        key.starts_with("shop:img:")
                            && !url.starts_with("data:")
                            && !url.starts_with("file:")
                    });
            if !shop_atlas_ids.is_empty() {
                super::image_cache::release(&shop_atlas_ids, cx);
            }
        }
        let (open_embed_messages, open_attachments) = self.collect_open_channel_media();
        let open_media = OpenChannelMedia {
            embed_messages: &open_embed_messages,
            attachments: &open_attachments,
        };
        let (dropped, freed_encoded) = evict_route_change_encoded_in(
            &mut self.images,
            &mut self.requested,
            open_surfaces,
            open_media,
            &protected,
            ROUTE_CHANGE_ENCODED_BUDGET,
            disk_cache_enabled,
        );
        let gone = self.images.take_gone_ids();
        if !gone.is_empty() {
            super::image_cache::forget_unpainted(&gone, cx);
        }
        if !dropped.is_empty() {
            self.images.shrink_sparse();
            super::image_retry::shrink_set_if_sparse(&mut self.requested);
        }
        if self.stores.member_lists.list_count() > 1 {
            self.prune_inactive_member_lists();
        }
        let freed_pixels = before_pixels.saturating_sub(super::image_cache::pixels_size().bytes);
        if freed_encoded.saturating_add(freed_pixels) >= ROUTE_CHANGE_HEAP_TRIM_MIN_BYTES {
            crate::heap_trim::wake();
        }
        if schedule_followup {
            let has_protected_departed = self.images.iter().any(|(key, image)| {
                protected.contains(&image.id)
                    && self.images.remembered_url(key).is_some_and(|url| {
                        route_change_encoded_evictable(
                            key,
                            url,
                            open_surfaces,
                            open_media,
                            disk_cache_enabled,
                        )
                    })
            });
            if has_protected_departed {
                let generation = ROUTE_TRIM_GEN.with(|cell| {
                    let next = cell.get().wrapping_add(1);
                    cell.set(next);
                    next
                });
                let root = self.weak.clone();
                cx.spawn(async move |cx| {
                    cx.background_executor()
                        .timer(ROUTE_CHANGE_FOLLOWUP_DELAY)
                        .await;
                    if ROUTE_TRIM_GEN.get() != generation {
                        return;
                    }
                    let _ = root.update(cx, |root, cx| {
                        root.trim_offscreen_on_route_change_pass(false, cx);
                    });
                })
                .detach();
            }
        }
    }

    /// Evicts untracked, unprotected, disk-cacheable encoded images belonging to closed transient
    /// surfaces that have been idle for at least `min_idle_ms`. Passing `min_idle_ms = 0` (used on
    /// `Reason::Hidden`) reclaims recently-visited closed-surface bytes (including off-route
    /// `shop:img:*`) immediately while keeping tiny `app_icon:*` previews warm.
    pub(super) fn evict_closed_surface_encoded(
        &mut self,
        now_ms: u64,
        min_idle_ms: u64,
        protected: &std::collections::HashSet<u64>,
        tracked: &std::collections::HashSet<u64>,
    ) {
        let open_surfaces = self.open_surfaces();
        let (open_embed_messages, open_attachments) = self.collect_open_channel_media();
        let open_media = OpenChannelMedia {
            embed_messages: &open_embed_messages,
            attachments: &open_attachments,
        };
        evict_closed_surface_encoded_in(
            &mut self.images,
            &mut self.requested,
            now_ms,
            min_idle_ms,
            open_surfaces,
            open_media,
            protected,
            tracked,
            crate::ui::start_cache::enabled(),
        );
    }

    /// Channels directly displayed in the main pane, thread split, or `SidebarChat` (docked or popped out).
    fn open_channel_set(&self) -> std::collections::HashSet<dc_state::Id> {
        let mut shown = std::collections::HashSet::new();
        shown.extend(self.channel);
        shown.extend(self.side_views().map(|side| side.channel));
        shown.extend(super::plugin_hooks::sidebar_chat::shown_channels());
        shown
    }

    /// The people whose fetched profile is on screen: this account, the open profiles, the open DM's recipient, and
    /// (bounded by [`MAX_PLUGIN_PROFILES`]) visible message authors / DM recipients / member-list rows when a plugin
    /// reading cached `profile:*` entries is active.
    fn shown_users(&self) -> std::collections::HashSet<dc_state::Id> {
        let mut keep = std::collections::HashSet::new();
        keep.extend(self.stores.current_user.as_ref().map(|user| user.id));
        keep.extend(self.profile.as_ref().map(|profile| profile.user));
        keep.extend(self.full_profile.as_ref().map(|profile| profile.user));
        keep.extend(
            self.current_dm()
                .and_then(|channel| self.stores.dm_recipient(channel))
                .map(|user| user.id),
        );
        let chat_profile_plugin = super::plugin_hooks::message_pronouns::on()
            || super::plugin_hooks::show_badges_in_chat::on();
        let banners_plugin = super::plugin_hooks::banners_everywhere::config().is_some();
        if chat_profile_plugin {
            let channels = self.open_channel_set();
            for channel in channels {
                if let Some(messages) = self.stores.messages.get(&channel) {
                    for message in messages.iter().rev() {
                        if keep.len() >= MAX_PLUGIN_PROFILES {
                            return keep;
                        }
                        keep.insert(message.author.id);
                    }
                }
            }
        }
        if banners_plugin {
            for dm in &self.stores.private_channels {
                for &recipient in &dm.recipients {
                    if keep.len() >= MAX_PLUGIN_PROFILES {
                        return keep;
                    }
                    keep.insert(recipient);
                }
            }
            if let Some(guild) = self.guild
                && let Some(list) = self.stores.member_lists.get(&guild)
            {
                for row in list.rows.populated_values() {
                    if keep.len() >= MAX_PLUGIN_PROFILES {
                        return keep;
                    }
                    if let dc_state::member_list::Row::Member { user, .. } = row {
                        keep.insert(user.id);
                    }
                }
            }
        }
        keep
    }

    /// Open channels plus thread starter references and open thread-browser threads whose latest messages are visible.
    pub(super) fn pinned_channel_set(&self) -> std::collections::HashSet<dc_state::Id> {
        let mut shown = self.open_channel_set();
        // A shown channel's "started a thread" cards and the thread browser's cards show their threads' latest
        // message, which is not fetched again while they stay open.
        let referenced: Vec<dc_state::Id> = shown
            .iter()
            .filter_map(|channel| self.stores.messages.get(channel))
            .flat_map(|messages| {
                messages
                    .iter()
                    .filter_map(|message| message.reference_channel_id)
            })
            .collect();
        shown.extend(referenced);
        if (self.thread_browser.is_some() || self.thread_modal)
            && let Some(guild) = self.current_guild()
        {
            shown.extend(guild.threads.iter().map(|thread| thread.id));
        }
        shown
    }

    fn build_store_pins(&mut self) -> dc_state::StorePins {
        let open_channels = self.pinned_channel_set();
        for &channel in &open_channels {
            self.stores.touch_channel(channel);
        }
        let mut active_guilds = std::collections::HashSet::new();
        active_guilds.extend(self.guild);
        for &channel in &open_channels {
            active_guilds.extend(self.stores.guild_of_channel(channel).map(|guild| guild.id));
        }
        dc_state::StorePins {
            open_channels,
            active_guilds,
            protected_users: self.shown_users(),
            logged_messages: super::plugin_hooks::message_logger_logged(),
        }
    }

    /// Forgets the messages of every channel that no surface shows, as the store does for a channel whose kept links
    /// expired (`clear_messages`): opening the channel fetches its newest page again. A channel that holds anything the
    /// server cannot give back is kept (and later partially trimmed to 50 server messages by `enforce_budget`): a
    /// message being sent or that failed, an ephemeral message, or a message the message logger kept.
    fn clear_unshown_channels(&mut self) {
        let shown = self.pinned_channel_set();
        let logged = super::plugin_hooks::message_logger_logged();
        let gone: Vec<dc_state::Id> = self
            .stores
            .messages
            .iter()
            .filter(|(channel, messages)| {
                !shown.contains(*channel) && all_server_recoverable(messages, &logged)
            })
            .map(|(channel, _)| *channel)
            .collect();
        for channel in gone {
            self.stores.clear_messages(channel);
        }
    }

    fn prune_ephemeral_fetched(&mut self) {
        prune_ephemeral_keys(
            &mut self.fetched,
            &mut self.requested,
            self.channel,
            self.game_profile.is_some(),
        );
    }
}

/// How long without a window draw before the periodic timer trims idle GPUI scratch buffers.
const GPUI_IDLE_TRIM_AFTER: Duration = Duration::from_secs(15);
/// Maximum draws across one [`PERIOD`] (10 s) tick still considered quiet (`<= 0.3 draws/s`), so focused idle
/// sessions with occasional presence/typing/caret ticks still reclaim dead GPUI scratch capacity without trimming
/// during active typing, scrolling, animations, or video calls.
const GPUI_QUIET_MAX_DRAWS: u64 = 3;
/// Minimum interval between quiet-rate trims when no draw burst or route change intervened.
const GPUI_QUIET_RETRIM_AFTER: Duration = Duration::from_secs(30);
/// Maximum delay before reclaiming high-water GPUI scratch buffers even while continuous animations
/// (such as `AlwaysAnimate` or playing GIFs) keep `delta_draws > GPUI_QUIET_MAX_DRAWS`.
const GPUI_ACTIVE_RETRIM_AFTER: Duration = Duration::from_secs(20);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct IdleRoute {
    guild: Option<dc_state::Id>,
    channel: Option<dc_state::Id>,
    shop: bool,
    discover: bool,
    quests: bool,
    nitro: bool,
    settings: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct IdleTrimState {
    prev_draws: Option<u64>,
    last_trimmed_draw: Option<u64>,
    last_trimmed_at: Option<Instant>,
    last_route: Option<IdleRoute>,
    pending_after_activity: bool,
    pending_since: Option<Instant>,
}

/// Releases high-water GPUI arenas, spare and oversized rendered frame/layout buffers, glyph raster bounds,
/// and idle platform GPU driver staging memory.
pub(super) fn trim_gpui_buffers(cx: &mut gpui::App) {
    cx.trim_frame_buffers();
}

fn idle_trim_due(
    state: &mut IdleTrimState,
    draws: u64,
    last_draw: Option<Instant>,
    route: IdleRoute,
    now: Instant,
) -> bool {
    if state.last_route.is_some_and(|prev| prev != route) {
        state.pending_after_activity = true;
        state.pending_since.get_or_insert(now);
    }
    state.last_route = Some(route);

    let delta_draws = state.prev_draws.map(|prev| draws.saturating_sub(prev));
    state.prev_draws = Some(draws);

    if delta_draws.is_some_and(|delta| delta > GPUI_QUIET_MAX_DRAWS) {
        state.pending_after_activity = true;
        state.pending_since.get_or_insert(now);
    }

    if state.last_trimmed_draw == Some(draws) {
        return false;
    }
    let Some(last_draw_at) = last_draw else {
        return false;
    };

    let fully_idle = now.saturating_duration_since(last_draw_at) >= GPUI_IDLE_TRIM_AFTER;
    let quiet = delta_draws.is_some_and(|delta| delta <= GPUI_QUIET_MAX_DRAWS);
    let quiet_ready = quiet
        && (state.pending_after_activity
            || state
                .last_trimmed_at
                .is_none_or(|at| now.saturating_duration_since(at) >= GPUI_QUIET_RETRIM_AFTER));
    let active_ready = state.pending_after_activity
        && state
            .pending_since
            .is_some_and(|since| now.saturating_duration_since(since) >= GPUI_ACTIVE_RETRIM_AFTER)
        && state
            .last_trimmed_at
            .is_none_or(|at| now.saturating_duration_since(at) >= GPUI_ACTIVE_RETRIM_AFTER);

    if fully_idle || quiet_ready || active_ready {
        state.last_trimmed_draw = Some(draws);
        state.last_trimmed_at = Some(now);
        state.pending_after_activity = false;
        state.pending_since = None;
        true
    } else {
        false
    }
}

thread_local! {
    static IDLE_TRIM_STATE: std::cell::Cell<IdleTrimState> = const {
        std::cell::Cell::new(IdleTrimState {
            prev_draws: None,
            last_trimmed_draw: None,
            last_trimmed_at: None,
            last_route: None,
            pending_after_activity: false,
            pending_since: None,
        })
    };
}

fn record_startup_baseline(state: &mut IdleTrimState, draws: u64, route: IdleRoute) {
    state.prev_draws = Some(draws);
    state.last_route = Some(route);
}

/// Evaluates whether the one-shot early startup quiet trim should run (at most once before steady-state
/// periodic trimming takes over). Fires when at most [`GPUI_QUIET_MAX_DRAWS`] draws occurred since the
/// preceding sample and at least one window frame has completed.
fn startup_quiet_trim_due(
    state: &mut IdleTrimState,
    draws: u64,
    last_draw: Option<Instant>,
    route: IdleRoute,
    now: Instant,
) -> bool {
    if state.last_trimmed_at.is_some() {
        return false;
    }
    if state.last_route.is_some_and(|prev| prev != route) {
        state.pending_after_activity = true;
        state.pending_since.get_or_insert(now);
    }
    state.last_route = Some(route);

    let delta_draws = state.prev_draws.map(|prev| draws.saturating_sub(prev));
    state.prev_draws = Some(draws);

    if delta_draws.is_some_and(|delta| delta > GPUI_QUIET_MAX_DRAWS) {
        state.pending_after_activity = true;
        state.pending_since.get_or_insert(now);
        return false;
    }
    if last_draw.is_none() || state.last_trimmed_draw == Some(draws) {
        return false;
    }
    if delta_draws.is_some_and(|delta| delta <= GPUI_QUIET_MAX_DRAWS) {
        state.last_trimmed_draw = Some(draws);
        state.last_trimmed_at = Some(now);
        state.pending_after_activity = false;
        state.pending_since = None;
        true
    } else {
        false
    }
}

fn record_gpui_startup_baseline(route: IdleRoute) {
    let draws = gpui::draw_phase_totals().3;
    let mut state = IDLE_TRIM_STATE.get();
    record_startup_baseline(&mut state, draws, route);
    IDLE_TRIM_STATE.set(state);
}

fn trim_gpui_buffers_startup_if_quiet(now: Instant, route: IdleRoute, cx: &mut gpui::App) -> bool {
    let draws = gpui::draw_phase_totals().3;
    let mut state = IDLE_TRIM_STATE.get();
    let due = startup_quiet_trim_due(&mut state, draws, cx.last_draw_at(), route, now);
    IDLE_TRIM_STATE.set(state);
    if due {
        cx.defer(|cx| {
            trim_gpui_buffers(cx);
            crate::heap_trim::wake();
        });
    }
    due
}

fn trim_gpui_buffers_if_idle(now: Instant, route: IdleRoute, cx: &mut gpui::App) {
    let draws = gpui::draw_phase_totals().3;
    let mut state = IDLE_TRIM_STATE.get();
    let due = idle_trim_due(&mut state, draws, cx.last_draw_at(), route, now);
    IDLE_TRIM_STATE.set(state);
    if due {
        cx.defer(|cx| {
            trim_gpui_buffers(cx);
            crate::heap_trim::wake();
        });
    }
}

/// While the GIF tab is open, the pictures of the view it shows stay in memory, scrolled out of sight or not:
/// scrolling back must not wait for the disk. Only that view's: the pictures of searches left behind, and all of
/// them once the picker is closed, follow the usual rules and come back from the disk cache.
fn shown_picker_ids(
    shown: &std::collections::HashSet<String>,
    id_of: impl Fn(&str) -> Option<u64>,
) -> Vec<u64> {
    shown
        .iter()
        .filter(|key| crate::net::is_picker_image(key))
        .filter_map(|key| id_of(key))
        .collect()
}

/// Whether any GIF picker surface (the chat expression picker's GIFs tab or the stacked `Choose GIF` modal) is open.
fn is_gif_picker_open(chat_tab_is_gifs: bool, crop_gif_picker_open: bool) -> bool {
    chat_tab_is_gifs || crop_gif_picker_open
}

/// Image IDs kept pinned for the currently open GIF picker surfaces (chat tab and/or `Choose GIF` crop modal).
fn active_gif_picker_shown_ids(
    chat_tab_is_gifs: bool,
    chat_shown: Option<&std::collections::HashSet<String>>,
    crop_shown: Option<&std::collections::HashSet<String>>,
    id_of: impl Fn(&str) -> Option<u64>,
) -> Vec<u64> {
    let mut ids = Vec::new();
    if chat_tab_is_gifs && let Some(shown) = chat_shown {
        ids.extend(shown_picker_ids(shown, &id_of));
    }
    if let Some(shown) = crop_shown {
        ids.extend(shown_picker_ids(shown, &id_of));
    }
    ids
}

/// `EPHEMERAL` of the message flags.
#[cfg(test)]
const FLAG_EPHEMERAL: u64 = dc_state::MESSAGE_FLAG_EPHEMERAL;

fn all_server_recoverable(
    messages: &[dc_state::Message],
    logged: &std::collections::HashSet<dc_state::Id>,
) -> bool {
    messages
        .iter()
        .all(|message| dc_state::is_server_recoverable_message(message, logged))
}

#[cfg(test)]
fn can_truncate_channel(
    channel: dc_state::Id,
    messages: &[dc_state::Message],
    shown: &std::collections::HashSet<dc_state::Id>,
    logged: &std::collections::HashSet<dc_state::Id>,
) -> bool {
    !shown.contains(&channel)
        && messages.len() > MESSAGE_LIMIT
        && all_server_recoverable(messages, logged)
}

fn is_shop_catalog_key(key: &str) -> bool {
    matches!(
        key,
        "shop:home" | "shop:orbs" | "shop:apps" | "shop:storefronts"
    ) || key.starts_with("shop:search:")
        || key.starts_with("shop:feed:")
        || key.starts_with("shop:skus:")
        || key.starts_with("shop:collections:")
        || key.starts_with("shop:gameshop:")
}

fn is_discover_catalog_key(key: &str) -> bool {
    key.starts_with("discover:servers:")
        || key.starts_with("discover:apps:")
        || key.starts_with("discover:app:")
        || key.starts_with("discover:profile:")
}

/// Prunes transient GIF search and trending-GIF result lists once the GIF picker is closed.
/// On the short 30 s idle pass (`keep_trending_gifs = true`, `keep_recent_searches = 8`), keeps
/// `gifs:trending-gifs` and the 8 most recent `gifs:search:*` payloads warm for instant re-open.
/// After `GIF_JSON_IDLE` (5 min) or under memory pressure / `HiddenAgain`, drops all of them.
/// Always keeps `gifs:trending` categories, account frecency favorites, and `GifCollections` intact.
fn prune_idle_gif_search_json(
    fetched: &mut std::collections::HashMap<String, serde_json::Value>,
    lru: &mut ProfileLru,
    keep_trending_gifs: bool,
    keep_recent_searches: usize,
) {
    if !keep_trending_gifs {
        fetched.remove("gifs:trending-gifs");
    }
    if keep_recent_searches == 0 {
        fetched.retain(|key, _| !key.starts_with("gifs:search:"));
        lru.order.clear();
        super::image_retry::shrink_map_if_sparse(&mut lru.order);
        return;
    }
    lru.order.retain(|key, _| fetched.contains_key(key));
    let mut keys: Vec<String> = fetched
        .keys()
        .filter(|key| key.starts_with("gifs:search:"))
        .cloned()
        .collect();
    keys.sort_unstable();
    let mut tracked: Vec<(u64, String)> = keys
        .into_iter()
        .map(|key| {
            let seq = lru.ensure_known(&key);
            (seq, key)
        })
        .collect();
    if tracked.len() > keep_recent_searches {
        let excess = tracked.len() - keep_recent_searches;
        tracked.sort_unstable();
        for (_, key) in tracked.into_iter().take(excess) {
            fetched.remove(&key);
            lru.order.remove(&key);
        }
    }
    super::image_retry::shrink_map_if_sparse(&mut lru.order);
}

/// Releases idle `shop:*` and `discover:*` catalog JSON from both `fetched` and `requested` after their parsed view
/// state is dropped, so reopening Shop or Discover cleanly re-fetches instead of stalling behind a stale sentinel.
/// `shop:purchases` keeps its `requested` mark (`owned_skus` stays cached); `shop:profile` and `profile:*` stay intact.
fn prune_idle_catalog_json(
    fetched: &mut std::collections::HashMap<String, serde_json::Value>,
    requested: &mut std::collections::HashSet<String>,
    drop_shop: bool,
    drop_discover: bool,
) {
    if drop_shop {
        fetched.retain(|key, _| key != "shop:purchases" && !is_shop_catalog_key(key));
        requested.retain(|key| !is_shop_catalog_key(key));
    }
    if drop_discover {
        fetched.retain(|key, _| !key.starts_with("discover:lurk:") && !is_discover_catalog_key(key));
        requested.retain(|key| !is_discover_catalog_key(key));
    }
}

fn profile_key_user(key: &str) -> Option<dc_state::Id> {
    key.strip_prefix("profile:")?
        .split(':')
        .next()?
        .parse::<dc_state::Id>()
        .ok()
}

/// Bounds fetched `profile:*` entries to `cap` using LRU eviction while always preserving every user in
/// `keep_users` (prioritizing `shown_users()` for `BannersEverywhere`, `MessagePronouns`, and `ShowBadgesInChat`).
fn prune_profiles_lru(
    fetched: &mut std::collections::HashMap<String, serde_json::Value>,
    requested: &mut std::collections::HashSet<String>,
    lru: &mut ProfileLru,
    keep_users: &std::collections::HashSet<dc_state::Id>,
    cap: usize,
) {
    lru.order.retain(|key, _| fetched.contains_key(key));
    let mut keys: Vec<String> = fetched
        .keys()
        .filter(|key| key.starts_with("profile:"))
        .cloned()
        .collect();
    keys.sort_unstable();
    let mut evictable: Vec<(u64, String)> = Vec::new();
    for key in &keys {
        if profile_key_user(key).is_some_and(|id| keep_users.contains(&id)) {
            lru.touch(key);
        } else {
            let seq = lru.ensure_known(key);
            evictable.push((seq, key.clone()));
        }
    }
    if keys.len() > cap {
        let excess = keys.len() - cap;
        evictable.sort_unstable();
        for (_, key) in evictable.into_iter().take(excess) {
            fetched.remove(&key);
            requested.remove(&key);
            lru.order.remove(&key);
        }
    }
    super::image_retry::shrink_map_if_sparse(&mut lru.order);
}

fn prune_ephemeral_keys(
    fetched: &mut std::collections::HashMap<String, serde_json::Value>,
    requested: &mut std::collections::HashSet<String>,
    open_channel: Option<dc_state::Id>,
    keep_game_profiles: bool,
) {
    if fetched.len() <= FETCHED_TOTAL_THRESHOLD {
        return;
    }
    let (mut games, mut apps, mut pins) = (0usize, 0usize, 0usize);
    for key in fetched.keys() {
        if key.starts_with("game-profile:") {
            games += 1;
        } else if key.starts_with("presence-app:") {
            apps += 1;
        } else if key.starts_with("pins:") {
            pins += 1;
        }
    }
    let drop_games = !keep_game_profiles && games > FETCHED_ACTIVITY_CAP;
    let drop_apps = apps > FETCHED_ACTIVITY_CAP;
    let drop_pins = pins > FETCHED_PINS_CAP;
    if !drop_games && !drop_apps && !drop_pins {
        return;
    }

    let mut gone = Vec::new();
    for key in fetched.keys() {
        if (drop_games && key.starts_with("game-profile:"))
            || (drop_apps && key.starts_with("presence-app:"))
        {
            gone.push(key.clone());
        } else if drop_pins && let Some(rest) = key.strip_prefix("pins:") {
            let id = rest.parse::<dc_state::Id>().ok();
            if id != open_channel {
                gone.push(key.clone());
            }
        }
    }
    for key in gone {
        fetched.remove(&key);
        requested.remove(&key);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_open_gif_picker_keeps_the_pictures_of_its_view_only() {
        let shown: std::collections::HashSet<String> = [
            "gif:1",
            "gif-category:cats",
            "gif-col:Saved",
            "gif:gone",
            "attachment:9",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect();
        let held = |key: &str| match key {
            "gif:1" => Some(1),
            "gif-category:cats" => Some(2),
            "gif-col:Saved" => Some(3),
            "attachment:9" => Some(4),
            // Evicted already, or another search's tile not shown now: nothing to keep.
            _ => None,
        };
        let mut ids = shown_picker_ids(&shown, held);
        ids.sort_unstable();
        assert_eq!(ids, vec![1, 2, 3]);
    }

    #[test]
    fn open_crop_gif_modal_counts_as_active_gif_picker_and_pins_its_shown_tiles() {
        assert!(!is_gif_picker_open(false, false));
        assert!(is_gif_picker_open(true, false));
        assert!(is_gif_picker_open(false, true));
        assert!(is_gif_picker_open(true, true));

        let chat_shown: std::collections::HashSet<String> =
            ["gif:chat-1"].into_iter().map(str::to_owned).collect();
        let crop_shown: std::collections::HashSet<String> = [
            "gif:crop-1",
            "gif-category:reactions",
            "recent-avatar:ignored",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect();
        let held = |key: &str| match key {
            "gif:chat-1" => Some(10),
            "gif:crop-1" => Some(20),
            "gif-category:reactions" => Some(21),
            "recent-avatar:ignored" => Some(99),
            _ => None,
        };
        // Chat GIF tab closed, crop GIF modal open: keeps crop modal tiles only.
        let mut crop_only =
            active_gif_picker_shown_ids(false, Some(&chat_shown), Some(&crop_shown), held);
        crop_only.sort_unstable();
        assert_eq!(crop_only, vec![20, 21]);
        // Both closed: pins nothing.
        assert!(active_gif_picker_shown_ids(false, Some(&chat_shown), None, held).is_empty());
        // Both open: pins both.
        let mut both =
            active_gif_picker_shown_ids(true, Some(&chat_shown), Some(&crop_shown), held);
        both.sort_unstable();
        assert_eq!(both, vec![10, 20, 21]);
    }

    #[test]
    fn a_long_list_keeps_its_newest_messages() {
        let mut list: Vec<u32> = (0..130).collect();
        assert!(keep_newest(&mut list));
        assert_eq!(list.len(), KEEP_MESSAGES);
        assert_eq!(list.first(), Some(&70));
        assert_eq!(list.last(), Some(&129));
    }

    #[test]
    fn a_list_at_the_limit_is_left_alone() {
        let mut list: Vec<u32> = (0..MESSAGE_LIMIT as u32).collect();
        assert!(!keep_newest(&mut list));
        assert_eq!(list.len(), MESSAGE_LIMIT);
    }

    #[test]
    fn profiles_lru_keeps_shown_users_and_enforces_normal_and_critical_caps() {
        let mut fetched = std::collections::HashMap::new();
        let mut requested = std::collections::HashSet::new();
        let mut lru = ProfileLru::default();
        for i in 1..=260u64 {
            let key = format!("profile:{i}");
            fetched.insert(key.clone(), serde_json::json!({}));
            requested.insert(key.clone());
            lru.touch(&key);
        }
        fetched.insert("profile:8:42".to_owned(), serde_json::json!({}));
        requested.insert("profile:8:42".to_owned());
        fetched.insert("pins:3".to_owned(), serde_json::json!({}));
        requested.insert("pins:3".to_owned());

        // Oldest user 7 is currently shown (e.g. BannersEverywhere / MessagePronouns / ShowBadgesInChat).
        let keep = std::collections::HashSet::from([7u64, 8u64]);
        prune_profiles_lru(
            &mut fetched,
            &mut requested,
            &mut lru,
            &keep,
            dc_state::StoreBudget::NORMAL.max_profiles,
        );
        let profile_count = fetched.keys().filter(|k| k.starts_with("profile:")).count();
        assert_eq!(profile_count, 200);
        assert!(fetched.contains_key("profile:7"));
        assert!(fetched.contains_key("profile:8"));
        assert!(fetched.contains_key("profile:8:42"));
        assert!(fetched.contains_key("profile:260"));
        assert!(!fetched.contains_key("profile:1"));
        assert!(!requested.contains("profile:1"));
        assert!(fetched.contains_key("pins:3"));

        // Under Critical pressure, keep up to 50 LRU profiles (not all-or-nothing 0), still keeping shown users.
        prune_profiles_lru(
            &mut fetched,
            &mut requested,
            &mut lru,
            &keep,
            dc_state::StoreBudget::CRITICAL.max_profiles,
        );
        let profile_count = fetched.keys().filter(|k| k.starts_with("profile:")).count();
        assert_eq!(profile_count, 50);
        assert!(fetched.contains_key("profile:7"));
        assert!(fetched.contains_key("profile:8"));
        assert!(fetched.contains_key("profile:8:42"));
        assert!(fetched.contains_key("profile:260"));
        assert!(!fetched.contains_key("profile:100"));
        assert!(!requested.contains("profile:100"));

        // When shown_users exceeds cap, every shown user still stays protected.
        let many_shown: std::collections::HashSet<dc_state::Id> = (210..=270).collect();
        for &id in &many_shown {
            fetched.insert(format!("profile:{id}"), serde_json::json!({}));
        }
        prune_profiles_lru(
            &mut fetched,
            &mut requested,
            &mut lru,
            &many_shown,
            dc_state::StoreBudget::CRITICAL.max_profiles,
        );
        for &id in &many_shown {
            assert!(fetched.contains_key(&format!("profile:{id}")));
        }
        assert!(!fetched.contains_key("profile:7"));
    }

    #[test]
    fn ephemeral_fetched_prunes_excess_while_keeping_active_entries() {
        let mut fetched = std::collections::HashMap::new();
        let mut requested = std::collections::HashSet::new();
        for i in 1..=160u64 {
            let k = format!("game-profile:{i}");
            fetched.insert(k.clone(), serde_json::json!([]));
            requested.insert(k);
        }
        for i in 1..=160u64 {
            let k = format!("presence-app:{i}");
            fetched.insert(k.clone(), serde_json::json!({}));
            requested.insert(k);
        }
        fetched.insert("pins:42".to_owned(), serde_json::json!([]));
        for i in 1..=40u64 {
            fetched.insert(format!("pins:{}", 100 + i), serde_json::json!([]));
        }
        prune_ephemeral_keys(&mut fetched, &mut requested, Some(42), false);
        assert!(!fetched.contains_key("game-profile:1"));
        assert!(!requested.contains("game-profile:1"));
        assert!(!fetched.contains_key("presence-app:1"));
        assert!(fetched.contains_key("pins:42"));
        assert!(!fetched.contains_key("pins:101"));
    }

    #[test]
    fn truncate_protects_thread_side_sidebar_chat_and_logged_messages() {
        let base_msg = dc_state::Message::from_value(&serde_json::json!({
            "id": "1",
            "channel_id": "30",
            "content": "",
            "timestamp": "2026-01-01T00:00:00+00:00",
            "author": {"id": "1", "username": "u"},
        }))
        .expect("message");
        let mut messages: Vec<dc_state::Message> = (1..=(MESSAGE_LIMIT as u64 + 5))
            .map(|id| {
                let mut msg = base_msg.clone();
                msg.id = id;
                msg
            })
            .collect();
        let shown = std::collections::HashSet::from([10u64, 20u64]);
        let empty = std::collections::HashSet::new();
        assert!(!can_truncate_channel(10, &messages, &shown, &empty));
        assert!(!can_truncate_channel(20, &messages, &shown, &empty));
        assert!(can_truncate_channel(30, &messages, &shown, &empty));

        let logged = std::collections::HashSet::from([3u64]);
        assert!(
            !can_truncate_channel(30, &messages, &shown, &logged),
            "channel with message-logger entries must not be truncated"
        );

        messages[0].flags = FLAG_EPHEMERAL;
        assert!(!can_truncate_channel(30, &messages, &shown, &empty));
        messages[0].flags = 0;
        messages[0].state = dc_state::MessageState::Sending;
        assert!(!can_truncate_channel(30, &messages, &shown, &empty));
    }

    #[test]
    fn idle_catalog_json_clears_shop_and_discover_reload_keys_while_keeping_profiles() {
        let mut fetched = std::collections::HashMap::from([
            ("shop:home".to_owned(), serde_json::json!({"blocks": [1, 2]})),
            ("shop:orbs".to_owned(), serde_json::json!({"blocks": [3]})),
            ("shop:skus:1:24".to_owned(), serde_json::json!([1, 2, 3])),
            ("shop:collections:0".to_owned(), serde_json::json!([])),
            ("shop:apps".to_owned(), serde_json::json!([])),
            ("shop:storefronts".to_owned(), serde_json::json!([])),
            ("shop:gameshop:9".to_owned(), serde_json::json!({})),
            ("shop:purchases".to_owned(), serde_json::json!([])),
            ("shop:search:99".to_owned(), serde_json::json!({})),
            ("shop:profile".to_owned(), serde_json::json!({"badges": []})),
            (
                "discover:servers:featured".to_owned(),
                serde_json::json!({"guilds": []}),
            ),
            (
                "discover:servers:search:1".to_owned(),
                serde_json::json!({"guilds": []}),
            ),
            (
                "discover:apps:collections".to_owned(),
                serde_json::json!([]),
            ),
            ("profile:42".to_owned(), serde_json::json!({"user": {}})),
        ]);
        let mut requested: std::collections::HashSet<String> = fetched.keys().cloned().collect();
        // A key previously stripped from `fetched` must still be cleared from `requested`.
        requested.insert("shop:skus:stale:1".to_owned());

        prune_idle_catalog_json(&mut fetched, &mut requested, true, true);
        for cleared in [
            "shop:home",
            "shop:orbs",
            "shop:skus:1:24",
            "shop:skus:stale:1",
            "shop:collections:0",
            "shop:apps",
            "shop:storefronts",
            "shop:gameshop:9",
            "shop:search:99",
            "discover:servers:featured",
            "discover:servers:search:1",
            "discover:apps:collections",
        ] {
            assert!(!fetched.contains_key(cleared), "fetched kept {cleared}");
            assert!(!requested.contains(cleared), "requested kept {cleared}");
        }
        assert!(!fetched.contains_key("shop:purchases"));
        assert!(requested.contains("shop:purchases"));
        assert!(fetched.contains_key("shop:profile"));
        assert!(fetched.contains_key("profile:42"));
    }

    #[test]
    fn idle_gif_search_prune_keeps_recent_on_short_idle_and_drops_on_full_prune() {
        let mut fetched = std::collections::HashMap::from([
            (
                "gifs:trending".to_owned(),
                serde_json::json!({"categories": []}),
            ),
            ("gifs:trending-gifs".to_owned(), serde_json::json!([])),
            (
                super::super::actions::FRECENCY_KEY.to_owned(),
                serde_json::json!({"settings": "abc"}),
            ),
        ]);
        let mut lru = ProfileLru::default();
        for i in 0..10 {
            let key = format!("gifs:search:q{i}");
            fetched.insert(key.clone(), serde_json::json!([i]));
            lru.touch(&key);
        }
        // Re-touch q0 so q1 and q2 become the two oldest searches.
        lru.touch("gifs:search:q0");

        // Short 30 s idle pass keeps trending-gifs and the 8 most recent searches.
        prune_idle_gif_search_json(&mut fetched, &mut lru, true, GIF_SEARCH_JSON_CAP);
        assert!(fetched.contains_key("gifs:trending"));
        assert!(fetched.contains_key("gifs:trending-gifs"));
        assert!(fetched.contains_key(super::super::actions::FRECENCY_KEY));
        assert!(fetched.contains_key("gifs:search:q0"));
        assert!(!fetched.contains_key("gifs:search:q1"));
        assert!(!fetched.contains_key("gifs:search:q2"));
        for i in 3..10 {
            assert!(fetched.contains_key(&format!("gifs:search:q{i}")));
        }

        // Full 5 min idle or pressure/HiddenAgain pass drops trending-gifs and all searches, keeping categories/frecency.
        prune_idle_gif_search_json(&mut fetched, &mut lru, false, 0);
        assert!(fetched.contains_key("gifs:trending"));
        assert!(fetched.contains_key(super::super::actions::FRECENCY_KEY));
        assert!(!fetched.contains_key("gifs:trending-gifs"));
        assert!(!fetched.keys().any(|key| key.starts_with("gifs:search:")));
        assert!(lru.order.is_empty());
    }

    #[test]
    fn shop_release_idle_catalog_keeps_wishlisted_products_and_clears_batches() {
        let mut state = super::super::shop::State::default();
        let make_product = |sku: &str| super::super::shop::data::Product {
            sku_id: sku.to_owned(),
            ..Default::default()
        };
        state
            .products
            .insert("keep".to_owned(), make_product("keep"));
        state
            .products
            .insert("drop".to_owned(), make_product("drop"));
        state
            .sku_batches
            .insert("shop:skus:drop:1".to_owned(), vec!["drop".to_owned()]);
        state.absent.insert("missing".to_owned());
        state.home = std::rc::Rc::new(super::super::shop::data::Home {
            categories: vec![super::super::shop::data::Category::default()],
            ..Default::default()
        });
        state.owned_skus.insert("owned".to_owned());

        let keep = std::collections::HashSet::from(["keep".to_owned()]);
        state.release_idle_catalog(&keep);
        assert!(state.home.categories.is_empty());
        assert!(state.products.contains_key("keep"));
        assert!(!state.products.contains_key("drop"));
        assert!(state.sku_batches.is_empty());
        assert!(state.absent.is_empty());
        assert!(state.owned_skus.contains("owned"));
    }

    #[test]
    fn discover_release_idle_catalog_resets_loads_and_keeps_lurks() {
        let mut state = super::super::discover::State::default();
        state.servers.featured = super::super::discover::Load::Ready(Vec::new());
        state
            .servers
            .by_category
            .insert(1, super::super::discover::Load::Ready(Vec::new()));
        state.servers.lurked.push(77);
        state.apps.collections = super::super::discover::Load::Ready(Vec::new());
        state
            .apps
            .details
            .insert(9, super::super::discover::Load::Ready(serde_json::json!({})));

        state.release_idle_catalog();
        assert_eq!(state.servers.featured, super::super::discover::Load::Idle);
        assert!(state.servers.by_category.is_empty());
        assert_eq!(state.servers.lurked, vec![77]);
        assert_eq!(state.apps.collections, super::super::discover::Load::Idle);
        assert!(state.apps.details.is_empty());
    }

    #[test]
    fn closed_surface_evictable_respects_open_surfaces_and_byte_read_exclusions() {
        let all_open = OpenSurfaces {
            shop: true,
            stickers: true,
            discover: true,
            settings: true,
            quests: true,
            nitro: true,
            profile: true,
            lightbox: true,
        };
        let all_closed = OpenSurfaces::default();
        let open_embeds = std::collections::HashSet::from([100u64, 200u64]);
        let open_attachments = std::collections::HashSet::from([501u64]);
        let open_media = OpenChannelMedia {
            embed_messages: &open_embeds,
            attachments: &open_attachments,
        };

        assert!(closed_surface_evictable(
            "sticker:7",
            "https://discord.com/stickers/7.json",
            OpenSurfaces {
                stickers: false,
                ..all_open
            },
            Some(open_media),
        ));
        assert!(!closed_surface_evictable(
            "sticker:7",
            "https://discord.com/stickers/7.json",
            OpenSurfaces {
                stickers: true,
                ..all_closed
            },
            Some(open_media),
        ));
        assert!(!closed_surface_evictable(
            super::super::nitro::home::BACKGROUND_KEY,
            "https://cdn.discordapp.com/assets/bg.png",
            all_closed,
            Some(open_media),
        ));
        assert!(!closed_surface_evictable(
            "nitro-home:wumpus",
            "https://cdn.discordapp.com/assets/wumpus.webp",
            all_closed,
            Some(open_media),
        ));
        assert!(!closed_surface_evictable(
            super::super::quests::HERO_VIDEO_KEY,
            "https://cdn.discordapp.com/assets/hero.mp4",
            all_closed,
            Some(open_media),
        ));
        assert!(closed_surface_evictable(
            "discover:img:https://cdn.discordapp.com/discovery-splashes/1/a.jpg",
            "https://cdn.discordapp.com/discovery-splashes/1/a.jpg",
            OpenSurfaces {
                discover: false,
                ..all_open
            },
            Some(open_media),
        ));
        let settings_closed = OpenSurfaces {
            settings: false,
            ..all_open
        };
        assert!(closed_surface_evictable(
            "app_icon:3",
            "https://discord.com/assets/abc.webp",
            settings_closed,
            Some(open_media),
        ));
        // Tiny `app_icon:*` previews remain excluded from thinning and 60 s atlas release.
        assert!(!thinnable(
            "app_icon:3",
            "https://discord.com/assets/abc.webp"
        ));
        assert!(!closed_surface_atlas_evictable(
            "app_icon:3",
            "https://discord.com/assets/abc.webp",
            all_closed,
        ));

        // Eagerly prefetched Settings art is evictable when Settings is closed and disk-cacheable.
        for (key, url) in [
            (
                "overlay_nux_first",
                "https://cdn.discordapp.com/assets/content/10b8ab47f3371360233219f4b20fa86155553ddb810ceb8688654738bf7e15d0.png",
            ),
            (
                "overlay_nux_settings",
                "https://cdn.discordapp.com/assets/content/2aa57f16c71171fc8e0edb8cca60735f1192195344d17fa667de6d3ca8163ba0.png",
            ),
            (
                "language-flag:en-US",
                "https://discordapp.com/assets/e6c45ebabdae3967.png",
            ),
            (
                "theme_upsell_banner",
                "https://cdn.discordapp.com/assets/content/568728735ebc2ee3eb3a7ab29d37c1f698f413d29cee50f9a19ed2d2eefea27f.svg",
            ),
        ] {
            assert!(
                crate::net::disk_cacheable_raw_image_kind(key, url),
                "{key} must be disk-cacheable"
            );
            assert!(closed_surface_evictable(key, url, settings_closed, None));
            assert!(!closed_surface_evictable(key, url, all_open, None));
            assert!(closed_surface_atlas_evictable(key, url, settings_closed));
        }

        // `connection-icon:*` is shared by Settings -> Connections and user profile modals.
        let conn_url = "https://discord.com/assets/ac961aa8d4bb48a5.svg";
        assert!(crate::net::disk_cacheable_raw_image_kind(
            "connection-icon:github:dark",
            conn_url
        ));
        assert!(!closed_surface_evictable(
            "connection-icon:github:dark",
            conn_url,
            settings_closed,
            None,
        ));
        assert!(closed_surface_evictable(
            "connection-icon:github:dark",
            conn_url,
            OpenSurfaces {
                settings: false,
                profile: false,
                ..all_open
            },
            None,
        ));

        // Closed-channel `embed:*` entries are evictable while open-channel embeds stay protected.
        let embed_url = "https://media.discordapp.net/external/abc/https/example.com/pic.png";
        assert!(crate::net::disk_cacheable_raw_image_kind(
            "embed:999:0:image",
            embed_url
        ));
        assert!(!closed_surface_evictable(
            "embed:100:0:image",
            embed_url,
            all_closed,
            Some(open_media),
        ));
        assert!(closed_surface_evictable(
            "embed:999:0:image",
            embed_url,
            all_closed,
            Some(open_media),
        ));
        assert!(!closed_surface_evictable(
            "embed:not-a-snowflake:0:image",
            embed_url,
            all_closed,
            Some(open_media),
        ));
        assert!(!closed_surface_atlas_evictable(
            "embed:999:0:image",
            embed_url,
            all_closed,
        ));
        // Closed-channel `attachment:*` and closed lightbox stage/original images are evictable.
        let att_url = "https://media.discordapp.net/attachments/1/2/photo.png";
        assert!(!closed_surface_evictable(
            "attachment:501",
            att_url,
            all_closed,
            Some(open_media),
        ));
        assert!(closed_surface_evictable(
            "attachment:999",
            att_url,
            all_closed,
            Some(open_media),
        ));
        assert!(closed_surface_evictable(
            "lightbox:original:attachment:501",
            att_url,
            all_closed,
            Some(open_media),
        ));
        assert!(closed_surface_evictable(
            "lightbox:stage:attachment:501",
            att_url,
            all_closed,
            Some(open_media),
        ));
        assert!(!closed_surface_evictable(
            "lightbox:original:attachment:501",
            att_url,
            OpenSurfaces {
                lightbox: true,
                ..all_closed
            },
            Some(open_media),
        ));
        assert!(is_animated_media_url(
            "https://cdn.discordapp.com/attachments/1/2/clip.gif"
        ));
        assert!(is_animated_media_url(
            "https://cdn.discordapp.com/attachments/1/2/clip.webp?animated=true"
        ));
        assert!(is_animated_media_url(
            "https://cdn.discordapp.com/media/v1/collectibles-shop/1/animated"
        ));
        assert!(!is_animated_media_url(att_url));
    }

    #[test]
    fn early_startup_quiet_trim_fires_once_when_settled_and_skips_bursts() {
        let t0 = Instant::now();
        let route = IdleRoute::default();
        let mut state = IdleTrimState::default();

        // Baseline sampled at t = 3 s.
        record_startup_baseline(&mut state, 20, route);
        // Active startup burst at t = 5 s (8 new draws > 3): must not trim.
        assert!(!startup_quiet_trim_due(
            &mut state,
            28,
            Some(t0 + Duration::from_secs(5)),
            route,
            t0 + Duration::from_secs(5),
        ));
        // Settled at t = 7 s (2 new draws <= 3): fires the one-shot startup trim before f0 (t = 9 s).
        assert!(startup_quiet_trim_due(
            &mut state,
            30,
            Some(t0 + Duration::from_secs(6)),
            route,
            t0 + Duration::from_secs(7),
        ));
        // Strictly one-shot: a subsequent startup check never fires again.
        assert!(!startup_quiet_trim_due(
            &mut state,
            31,
            Some(t0 + Duration::from_secs(8)),
            route,
            t0 + Duration::from_secs(8),
        ));
        // First regular 10 s periodic tick respects the 30 s cooldown after the startup trim.
        assert!(!idle_trim_due(
            &mut state,
            32,
            Some(t0 + Duration::from_secs(9)),
            route,
            t0 + Duration::from_secs(10),
        ));
        // Once the 30 s cooldown elapses at t = 37 s, regular quiet re-trimming resumes normally.
        assert!(idle_trim_due(
            &mut state,
            34,
            Some(t0 + Duration::from_secs(36)),
            route,
            t0 + Duration::from_secs(37),
        ));
    }

    #[test]
    fn gpui_idle_trim_waits_for_settled_window_and_dedupes() {
        let base = Instant::now();
        let route = IdleRoute::default();
        let before = base + Duration::from_secs(14);
        let at_limit = base + GPUI_IDLE_TRIM_AFTER;

        let mut state = IdleTrimState::default();
        assert!(!idle_trim_due(&mut state, 1, None, route, at_limit));

        let mut state = IdleTrimState::default();
        assert!(!idle_trim_due(&mut state, 1, Some(base), route, before));

        let mut state = IdleTrimState::default();
        assert!(idle_trim_due(&mut state, 1, Some(base), route, at_limit));
        assert!(!idle_trim_due(&mut state, 1, Some(base), route, at_limit));
        assert!(idle_trim_due(
            &mut state,
            2,
            Some(base),
            route,
            at_limit + Duration::from_secs(1)
        ));
    }

    #[test]
    fn gpui_idle_trim_fires_on_quiet_focused_ticks_and_skips_active_bursts() {
        let t0 = Instant::now();
        let friends = IdleRoute::default();
        let shop = IdleRoute {
            shop: true,
            ..IdleRoute::default()
        };
        let mut state = IdleTrimState::default();

        // First periodic sample records baseline draw count without trimming mid-startup.
        assert!(!idle_trim_due(
            &mut state,
            50,
            Some(t0 + Duration::from_secs(9)),
            friends,
            t0 + Duration::from_secs(10),
        ));

        // Next 10 s on focused Friends has 2 occasional presence/caret draws (<= 3): trims even with recent draw!
        assert!(idle_trim_due(
            &mut state,
            52,
            Some(t0 + Duration::from_secs(18)),
            friends,
            t0 + Duration::from_secs(20),
        ));

        // Continued quiet draws wait for the 30 s cooldown before trimming again.
        assert!(!idle_trim_due(
            &mut state,
            54,
            Some(t0 + Duration::from_secs(28)),
            friends,
            t0 + Duration::from_secs(30),
        ));
        assert!(!idle_trim_due(
            &mut state,
            56,
            Some(t0 + Duration::from_secs(38)),
            friends,
            t0 + Duration::from_secs(40),
        ));
        assert!(idle_trim_due(
            &mut state,
            58,
            Some(t0 + Duration::from_secs(48)),
            friends,
            t0 + Duration::from_secs(50),
        ));

        // Active typing / scrolling / Shop burst (> 3 draws in 10 s): never trims while busy.
        assert!(!idle_trim_due(
            &mut state,
            95,
            Some(t0 + Duration::from_secs(59)),
            shop,
            t0 + Duration::from_secs(60),
        ));
        // Returning to Friends during tail of burst still skips.
        assert!(!idle_trim_due(
            &mut state,
            120,
            Some(t0 + Duration::from_secs(69)),
            friends,
            t0 + Duration::from_secs(70),
        ));
        // Once Friends settles to <= 3 draws per 10 s, trims immediately without waiting 30 s.
        assert!(idle_trim_due(
            &mut state,
            123,
            Some(t0 + Duration::from_secs(79)),
            friends,
            t0 + Duration::from_secs(80),
        ));

        // Route change with only 1-2 draws triggers an immediate post-route trim on the next quiet tick.
        assert!(idle_trim_due(
            &mut state,
            125,
            Some(t0 + Duration::from_secs(89)),
            shop,
            t0 + Duration::from_secs(90),
        ));

        // Zero new draws since last trim: never trims redundantly across repeated 10 s idle ticks.
        for secs in [100, 110, 120, 130] {
            assert!(!idle_trim_due(
                &mut state,
                125,
                Some(t0 + Duration::from_secs(89)),
                shop,
                t0 + Duration::from_secs(secs),
            ));
        }
    }

    #[test]
    fn gpui_idle_trim_reclaims_periodically_during_continuous_animations() {
        let t0 = Instant::now();
        let friends = IdleRoute::default();
        let mut state = IdleTrimState::default();

        // Startup baseline + continuous 60fps animation (`delta_draws = 600 > 3`).
        assert!(!idle_trim_due(&mut state, 10, Some(t0), friends, t0));
        assert!(!idle_trim_due(
            &mut state,
            610,
            Some(t0 + Duration::from_secs(10)),
            friends,
            t0 + Duration::from_secs(10),
        ));
        assert!(!idle_trim_due(
            &mut state,
            1210,
            Some(t0 + Duration::from_secs(20)),
            friends,
            t0 + Duration::from_secs(20),
        ));
        assert!(
            idle_trim_due(
                &mut state,
                1810,
                Some(t0 + Duration::from_secs(30)),
                friends,
                t0 + Duration::from_secs(30),
            ),
            "sustained animation must still trigger high-water trim after GPUI_ACTIVE_RETRIM_AFTER"
        );
    }

    #[test]
    fn critical_pre_release_snapshot_protects_on_screen_encoded_assets() {
        let mut images = super::super::image_retry::Images::default();
        let payload = vec![0xAB; 64];
        let mut insert = |key: &str, byte: u8| -> u64 {
            let mut bytes = payload.clone();
            bytes[0] = byte;
            let image = std::sync::Arc::new(gpui::Image::from_bytes(gpui::ImageFormat::Webp, bytes));
            let id = image.id;
            images.remember_url(key, &format!("https://cdn.discordapp.com/test/{byte}.webp"));
            images.insert(key.to_owned(), image);
            id
        };
        let emoji_id = insert("custom-animated:101", 1);
        let avatar_id = insert("avatar:202", 2);
        let nameplate_id = insert("nameplate:303", 3);
        let deco_id = insert("avatar-decoration:404", 4);
        let offscreen_id = insert("attachment:505", 5);

        // Moderate keeps on-screen decoded entries while dropping off-screen ones.
        let mut tracker: super::super::image_cache::Tracker<u8> =
            super::super::image_cache::Tracker::new(1024, Duration::from_secs(60));
        let now = Instant::now();
        tracker.painted(1, [(offscreen_id, 5, 16)], now);
        tracker.painted(1, [(emoji_id, 1, 16), (avatar_id, 2, 16)], now);
        assert_eq!(tracker.evict_idle(now, Duration::ZERO), vec![5]);
        assert_eq!(tracker.len(), 2);

        // Snapshot taken before Critical drops decoded images and sprite composites.
        let mut pre_release = tracker.protected_ids();
        pre_release.extend([nameplate_id, deco_id]);

        // Critical releases all decoded entries before `trim_memory_under_pressure` runs.
        assert_eq!(tracker.take_all().len(), 2);
        assert_eq!(tracker.len(), 0);
        // Simulate sprite-composite caches already cleared: merge post-release ids with the pre-release snapshot.
        let mut protected = tracker.protected_ids();
        protected.extend(pre_release);

        let at_ms = super::super::image_retry::now_ms() + 1_000_000;
        let dropped = images.evict_with_shop_idle(
            at_ms,
            &protected,
            0,
            0,
            0,
            0,
            None,
        );
        assert_eq!(dropped, vec!["attachment:505".to_owned()]);
        assert!(images.contains_key("custom-animated:101"));
        assert!(images.contains_key("avatar:202"));
        assert!(images.contains_key("nameplate:303"));
        assert!(images.contains_key("avatar-decoration:404"));

        // Without the pre-release composite ids, sprite-composite sources would be evicted under Critical pressure.
        let post_only = tracker.protected_ids();
        let mut dropped_without_snapshot =
            images.evict_with_shop_idle(at_ms, &post_only, 0, 0, 0, 0, None);
        dropped_without_snapshot.sort();
        assert_eq!(
            dropped_without_snapshot,
            vec![
                "avatar-decoration:404".to_owned(),
                "nameplate:303".to_owned(),
            ]
        );
    }

    #[test]
    fn hidden_immediate_closed_surface_eviction_keeps_active_pins_and_app_icons() {
        let mut images = super::super::image_retry::Images::default();
        let mut requested = std::collections::HashSet::new();
        let now_ms = super::super::image_retry::now_ms();
        let payload = vec![0xCD; 64];
        let mut insert = |key: &str, url: &str, byte: u8| -> u64 {
            let mut bytes = payload.clone();
            bytes[0] = byte;
            let image =
                std::sync::Arc::new(gpui::Image::from_bytes(gpui::ImageFormat::Webp, bytes));
            let id = image.id;
            images.remember_url(key, url);
            images.insert(key.to_owned(), image);
            requested.insert(key.to_owned());
            id
        };

        let nitro_evict = "nitro-art:hero-banner";
        let shop_evict = "shop:img:https://cdn.discordapp.com/collectibles-shop/1/static.png";
        let shop_pinned_by_anim =
            "shop:img:https://cdn.discordapp.com/avatar-decoration-presets/2/anim.png";
        let nitro_tracked = "nitro-art:still-tracked";
        let app_icon = "app_icon:3";
        let open_embed = "embed:100:0:image";
        let closed_embed = "embed:999:0:image";
        let conn_icon = "connection-icon:github:dark";
        let data_nitro = "nitro-art:inline";
        let nameplate = "nameplate:777";
        let avatar_live = "avatar-live:888";

        insert(
            nitro_evict,
            "https://cdn.discordapp.com/assets/nitro_hero.webp",
            1,
        );
        insert(
            shop_evict,
            "https://cdn.discordapp.com/collectibles-shop/1/static.png",
            2,
        );
        let shop_anim_id = insert(
            shop_pinned_by_anim,
            "https://cdn.discordapp.com/avatar-decoration-presets/2/anim.png",
            3,
        );
        let nitro_tracked_id = insert(
            nitro_tracked,
            "https://cdn.discordapp.com/assets/nitro_tracked.webp",
            4,
        );
        insert(app_icon, "https://discord.com/assets/app_icon_3.webp", 5);
        insert(
            open_embed,
            "https://media.discordapp.net/external/open/https/example.com/a.png",
            6,
        );
        insert(
            closed_embed,
            "https://media.discordapp.net/external/closed/https/example.com/b.png",
            7,
        );
        insert(conn_icon, "https://discord.com/assets/github.svg", 8);
        insert(data_nitro, "data:image/png;base64,AAAA", 9);
        let nameplate_id = insert(
            nameplate,
            "https://cdn.discordapp.com/collectibles-shop/777/nameplate.webp",
            10,
        );
        let avatar_live_id = insert(
            avatar_live,
            "https://cdn.discordapp.com/avatars/888/a_live.gif",
            11,
        );

        let open_embeds = std::collections::HashSet::from([100u64]);
        let open_attachments = std::collections::HashSet::new();
        let open_media = OpenChannelMedia {
            embed_messages: &open_embeds,
            attachments: &open_attachments,
        };
        // `protected` covers on-screen + AlwaysAnimate active pins (including composed nameplates and
        // a `shop:img:*` reused by an active member-avatar decoration).
        let protected =
            std::collections::HashSet::from([shop_anim_id, nameplate_id, avatar_live_id]);
        let tracked = std::collections::HashSet::from([nitro_tracked_id]);

        // Periodic tick (`CLOSED_SURFACE_IDLE_MS`) keeps recently touched entries untouched.
        let closed_except_profile = OpenSurfaces {
            profile: true,
            ..OpenSurfaces::default()
        };
        let periodic = evict_closed_surface_encoded_in(
            &mut images,
            &mut requested,
            now_ms.saturating_add(5_000),
            CLOSED_SURFACE_IDLE_MS,
            closed_except_profile,
            open_media,
            &protected,
            &tracked,
            true,
        );
        assert!(periodic.is_empty());

        // When disk cache is disabled, nothing is dropped on immediate hide.
        let no_disk = evict_closed_surface_encoded_in(
            &mut images,
            &mut requested,
            now_ms,
            0,
            closed_except_profile,
            open_media,
            &protected,
            &tracked,
            false,
        );
        assert!(no_disk.is_empty());

        // Active Nitro/Shop routes keep their own route art even on immediate `Reason::Hidden` (`min_idle_ms = 0`).
        let routes_open = OpenSurfaces {
            nitro: true,
            shop: true,
            profile: true,
            ..OpenSurfaces::default()
        };
        let mut active_route_dropped = evict_closed_surface_encoded_in(
            &mut images,
            &mut requested,
            now_ms,
            0,
            routes_open,
            open_media,
            &protected,
            &tracked,
            true,
        );
        active_route_dropped.sort();
        assert_eq!(active_route_dropped, vec![closed_embed.to_owned()]);
        assert!(!requested.contains(closed_embed));
        assert!(images.contains_key(nitro_evict));
        assert!(images.contains_key(shop_evict));

        // Once off-route on `Reason::Hidden` (`min_idle_ms = 0`), disk-cacheable `nitro-art:*` and
        // `shop:img:*` are evicted immediately without waiting 30 s, while active pins, tracked tiles,
        // open-channel embeds, open-profile `connection-icon:*`, `data:` URLs, and `app_icon:*` stay.
        let mut hidden_dropped = evict_closed_surface_encoded_in(
            &mut images,
            &mut requested,
            now_ms,
            0,
            closed_except_profile,
            open_media,
            &protected,
            &tracked,
            true,
        );
        hidden_dropped.sort();
        assert_eq!(
            hidden_dropped,
            vec![nitro_evict.to_owned(), shop_evict.to_owned()]
        );
        assert!(!requested.contains(nitro_evict));
        assert!(!requested.contains(shop_evict));
        assert!(images.contains_key(shop_pinned_by_anim));
        assert!(images.contains_key(nitro_tracked));
        assert!(images.contains_key(app_icon));
        assert!(images.contains_key(open_embed));
        assert!(images.contains_key(conn_icon));
        assert!(images.contains_key(data_nitro));
        assert!(images.contains_key(nameplate));
        assert!(images.contains_key(avatar_live));
    }

    #[test]
    fn route_change_evicts_departed_channel_and_shop_media_to_budget_keeping_active_and_picker() {
        let mut images = super::super::image_retry::Images::default();
        let mut requested = std::collections::HashSet::new();
        let mut insert = |key: &str, url: &str, size: usize, seed: u8, at_ms: u64| -> u64 {
            let mut bytes = vec![seed; size];
            bytes[0] = seed;
            let image =
                std::sync::Arc::new(gpui::Image::from_bytes(gpui::ImageFormat::Png, bytes));
            let id = image.id;
            images.remember_url(key, url);
            images.insert_at(key.to_owned(), image, at_ms);
            requested.insert(key.to_owned());
            id
        };

        let chunk = 1024 * 1024;
        // Departed channel + closed lightbox + departed Shop art (total 4 MiB, freshly touched at t=9999).
        insert(
            "attachment:200",
            "https://media.discordapp.net/attachments/1/200/old.png",
            chunk,
            1,
            1_000,
        );
        insert(
            "embed:201:0:image",
            "https://media.discordapp.net/external/old/https/example.com/e.png",
            chunk,
            2,
            2_000,
        );
        insert(
            "lightbox:original:attachment:200",
            "https://media.discordapp.net/attachments/1/200/old_full.png",
            chunk,
            3,
            3_000,
        );
        insert(
            "shop:img:https://cdn.discordapp.com/media/v1/collectibles-shop/9/static",
            "https://cdn.discordapp.com/media/v1/collectibles-shop/9/static",
            chunk,
            4,
            4_000,
        );
        // Active channel media, pinned GIF picker tile, and protected on-screen Shop decoration must stay.
        insert(
            "attachment:100",
            "https://media.discordapp.net/attachments/1/100/active.png",
            chunk,
            5,
            500,
        );
        insert(
            "embed:101:0:image",
            "https://media.discordapp.net/external/new/https/example.com/active.png",
            chunk,
            6,
            500,
        );
        let picker_id = insert(
            "gif:555",
            "https://media.tenor.com/abc/tile.webp",
            chunk,
            7,
            500,
        );
        let protected_shop_id = insert(
            "shop:img:https://cdn.discordapp.com/avatar-decoration-presets/8/static.png",
            "https://cdn.discordapp.com/avatar-decoration-presets/8/static.png",
            chunk,
            8,
            500,
        );

        let open_embeds = std::collections::HashSet::from([101u64]);
        let open_attachments = std::collections::HashSet::from([100u64]);
        let open_media = OpenChannelMedia {
            embed_messages: &open_embeds,
            attachments: &open_attachments,
        };
        let protected = std::collections::HashSet::from([picker_id, protected_shop_id]);
        let open_surfaces = OpenSurfaces::default();

        let (dropped, freed) = evict_route_change_encoded_in(
            &mut images,
            &mut requested,
            open_surfaces,
            open_media,
            &protected,
            ROUTE_CHANGE_ENCODED_BUDGET,
            true,
        );
        // Oldest 2 MiB of departed media evicted immediately (recent_ms = 0), keeping 2 MiB budget.
        assert_eq!(
            dropped,
            vec!["attachment:200".to_owned(), "embed:201:0:image".to_owned()]
        );
        assert_eq!(freed, 2 * chunk);
        assert!(!requested.contains("attachment:200"));
        assert!(!requested.contains("embed:201:0:image"));
        assert!(images.contains_key("lightbox:original:attachment:200"));
        assert!(images.contains_key(
            "shop:img:https://cdn.discordapp.com/media/v1/collectibles-shop/9/static"
        ));
        assert!(images.contains_key("attachment:100"));
        assert!(images.contains_key("embed:101:0:image"));
        assert!(images.contains_key("gif:555"));
        assert!(images.contains_key(
            "shop:img:https://cdn.discordapp.com/avatar-decoration-presets/8/static.png"
        ));
    }

    #[test]
    fn large_protected_static_disk_backed_images_thin_while_small_animated_and_active_lightbox_stay()
    {
        let mut images = super::super::image_retry::Images::default();
        let mut insert = |key: &str, url: &str, format: gpui::ImageFormat, size: usize, seed: u8| {
            let image = std::sync::Arc::new(gpui::Image::from_bytes(format, vec![seed; size]));
            let id = image.id;
            images.remember_url(key, url);
            images.insert(key.to_owned(), image);
            id
        };

        let large_chat_id = insert(
            "attachment:10",
            "https://media.discordapp.net/attachments/1/10/big.png",
            gpui::ImageFormat::Png,
            PROTECTED_THIN_MIN_BYTES,
            1,
        );
        let large_shop_id = insert(
            "shop:img:https://cdn.discordapp.com/media/v1/collectibles-shop/10/static",
            "https://cdn.discordapp.com/media/v1/collectibles-shop/10/static",
            gpui::ImageFormat::Png,
            PROTECTED_THIN_MIN_BYTES + 1024,
            2,
        );
        let small_protected_id = insert(
            "attachment:11",
            "https://media.discordapp.net/attachments/1/11/small.png",
            gpui::ImageFormat::Png,
            PROTECTED_THIN_MIN_BYTES - 1,
            3,
        );
        let small_offscreen_id = insert(
            "attachment:12",
            "https://media.discordapp.net/attachments/1/12/offscreen.png",
            gpui::ImageFormat::Png,
            1024,
            4,
        );
        let anim_url_id = insert(
            "attachment:13",
            "https://media.discordapp.net/attachments/1/13/loop.gif",
            gpui::ImageFormat::Png,
            PROTECTED_THIN_MIN_BYTES + 2048,
            5,
        );
        let nitro_bg_id = insert(
            super::super::nitro::home::BACKGROUND_KEY,
            "https://cdn.discordapp.com/assets/bg.png",
            gpui::ImageFormat::Png,
            PROTECTED_THIN_MIN_BYTES + 2048,
            6,
        );
        let active_lightbox_id = insert(
            "lightbox:stage:attachment:14",
            "https://media.discordapp.net/attachments/1/14/zoom.png",
            gpui::ImageFormat::Png,
            PROTECTED_THIN_MIN_BYTES + 2048,
            7,
        );
        let active_lightbox_src_id = insert(
            "attachment:14",
            "https://media.discordapp.net/attachments/1/14/zoom.png",
            gpui::ImageFormat::Png,
            PROTECTED_THIN_MIN_BYTES + 2048,
            8,
        );

        let hollow = std::collections::HashSet::from([
            large_chat_id,
            large_shop_id,
            small_protected_id,
            small_offscreen_id,
            anim_url_id,
            nitro_bg_id,
            active_lightbox_id,
            active_lightbox_src_id,
        ]);
        let protected = std::collections::HashSet::from([
            large_chat_id,
            large_shop_id,
            small_protected_id,
            anim_url_id,
            nitro_bg_id,
            active_lightbox_id,
            active_lightbox_src_id,
        ]);

        let thinned = images.thin_drawn_if(&hollow, |key, url, id, bytes_len| {
            thinnable_entry(
                key,
                url,
                id,
                bytes_len,
                &protected,
                true,
                Some("attachment:14"),
                true,
            )
        });
        let thinned_ids: std::collections::HashSet<u64> = thinned.iter().map(|i| i.id).collect();
        assert_eq!(
            thinned_ids,
            std::collections::HashSet::from([large_chat_id, large_shop_id, small_offscreen_id])
        );
        assert!(!images.has_bytes("attachment:10"));
        assert!(!images.has_bytes(
            "shop:img:https://cdn.discordapp.com/media/v1/collectibles-shop/10/static"
        ));
        assert!(!images.has_bytes("attachment:12"));
        assert!(images.has_bytes("attachment:11"));
        assert!(images.has_bytes("attachment:13"));
        assert!(images.has_bytes(super::super::nitro::home::BACKGROUND_KEY));
        assert!(images.has_bytes("lightbox:stage:attachment:14"));
        assert!(images.has_bytes("attachment:14"));
    }
}
