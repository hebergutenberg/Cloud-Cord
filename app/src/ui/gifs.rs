//! The expression picker's GIFs tab, measured in `design/dom/pickers/gif-darker-cozy.json` (categories) and
//! `gif-trending-darker-cozy.json` (a result list). Data from module 497685 / 821102: `GET /gifs/trending` gives the
//! category tiles, `GET /gifs/trending-gifs` and `GET /gifs/search?q=` the results (`media_format=tinywebp`). Picking a
//! GIF posts `POST /gifs/select {id, q}` and sends its page URL as the message, as recorded in `TRAFFIC/gif-send.json`.
//! gpui cannot play webm, so tiles prefer decodable image `src` (`tinywebp`) and fall back to `gif_src`.

use super::{Root, color, editor_style, icon};
use crate::editor::{Editor, EditorEvent};
use crate::net::Request;
use crate::parity::Parity;
use gpui::{
    AnyElement, Context, Entity, FontWeight, IntoElement, SharedString, Subscription, Window, div,
    prelude::*, px,
};
use serde_json::{Value, json};

const TRENDING_KEY: &str = "gifs:trending";
const TRENDING_GIFS_KEY: &str = "gifs:trending-gifs";
const SEARCH_PREFIX: &str = "gifs:search:";
/// The Favorites tile's picture when nothing is favourited yet (the capture's `categoryFadeBlurple` tile).
const FAVORITES_PICTURE: &str = "https://media.giphy.com/media/1TOSaJsWtnhe0/giphy.gif";
const GAP: f32 = 12.;
/// `GIF_PICKER_QUERY` asks for 50 results.
const SEARCH_LIMIT: u32 = 50;
/// `debounce(y, 250)` of module 497685: a search goes out once the typing has rested this long.
const SEARCH_DEBOUNCE_MS: u64 = 250;
/// How far beyond the list's view tiles ask for their pictures: one view above and below, as the masonry list keeps
/// a chunk of items mounted around what shows.
const LOAD_AHEAD: f32 = 1.;
/// Maximum category cover tiles prefetched immediately when `/gifs/trending` arrives; remaining covers load on scroll.
const EAGER_CATEGORY_COVERS: usize = 12;
/// Number of placeholder rows drawn while `/gifs/trending` categories are loading (2 columns x 4 rows = 8 tiles).
const CATEGORY_SKELETON_ROWS: usize = 4;
/// Deterministic masonry heights (120..=220px) drawn while Trending GIFs or a search request is in flight.
const RESULT_SKELETON_HEIGHTS: [f32; 8] = [140., 185., 210., 130., 165., 195., 125., 175.];
/// Capture only: when the picker's view last changed, for the harness's `gif wait`.
#[cfg(feature = "capture")]
static VIEW_CHANGED: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GifPickerTarget {
    SendToChat,
    PickForCrop,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct GifPickerConfig {
    pub id_prefix: &'static str,
    /// Inner panel width in CSS pixels (`478.` for the 480px modal inside 1px borders; `picker.width` minus borders for chat).
    pub panel_width: f32,
    pub max_cols: usize,
    pub hide_favorites: bool,
    pub show_favorite_star: bool,
    pub transparent_content_bg: bool,
    pub heading_color: &'static str,
    pub top_padding: f32,
    pub target: GifPickerTarget,
}

#[derive(Clone, Copy)]
enum ClearAction {
    BackToCategories(GifPickerTarget),
    ClearFavorites,
}

/// Column count and floored tile width for an inner picker width (`12px` outer padding, `12px` gutter).
/// Matches `floor(width / 200).clamp(1, max_cols)`: at `478px` modal inner width yields `(2, 221.0)`;
/// at `496px` chat inner width yields `(2, 230.0)`.
pub(crate) fn gif_grid_metrics(inner_width: f32, max_cols: usize) -> (usize, f32) {
    let space = (inner_width - 24.).max(1.);
    let columns = ((inner_width / 200.).floor().max(1.) as usize).clamp(1, max_cols.max(1));
    // Round down so flex wrapping keeps the final column on the same row.
    let tile = ((space - (columns - 1) as f32 * GAP) / columns as f32)
        .floor()
        .max(1.);
    (columns, tile)
}

/// Starting view when a GIF picker opens: `BetterGifPicker` redirects only when Favorites are shown.
pub(crate) fn initial_gif_view(hide_favorites: bool, better_gif_picker_on: bool) -> GifView {
    if !hide_favorites && better_gif_picker_on {
        GifView::Favorites
    } else {
        GifView::Categories
    }
}

/// Which category sections appear on the front page: `(show_collections, show_favorites, show_standard_categories)`.
pub(crate) fn category_tile_flags(
    hide_favorites: bool,
    only_show_collections: bool,
) -> (bool, bool, bool) {
    if hide_favorites {
        (false, false, true)
    } else {
        (true, !only_show_collections, !only_show_collections)
    }
}

fn gif_search_placeholder() -> String {
    super::plugin_hooks::gif_provider_placeholder()
        .unwrap_or_else(|| dc_intl::t("T1Frnm").to_owned())
}

fn skeleton_masonry(heights: &[f32], count: usize) -> Vec<(usize, f32, f32)> {
    let count = count.max(1);
    let mut columns = vec![0f32; count];
    heights
        .iter()
        .map(|&height| {
            let column = (0..count)
                .min_by(|&a, &b| columns[a].total_cmp(&columns[b]))
                .unwrap_or(0);
            let top = columns[column];
            columns[column] += height + GAP;
            (column, top, height)
        })
        .collect()
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum GifView {
    Categories,
    Favorites,
    Trending,
    Search(String),
    Collection(String),
}

pub(crate) struct Gifs {
    pub view: GifView,
    pub search: Entity<Editor>,
    /// "Search Favorites" in the Favorites header (module 649529 `renderHeaderContent`, shown while any are kept).
    pub favorites_search: Entity<Editor>,
    _events: Subscription,
    _favorites_events: Subscription,
    /// The scroll of the category grid: covers beyond the initial batch load as they approach the view.
    pub categories_scroll: gpui::ScrollHandle,
    /// The scroll of the result list: only the tiles in or near its view ask for their pictures.
    pub results_scroll: gpui::ScrollHandle,
    /// Counts the search field's edits: a search goes out once the typing has rested (`debounce(y, 250)`).
    pub search_edits: u64,
    /// The last search whose answer arrived: its tiles stay while the next query is on its way
    /// (`GIF_PICKER_QUERY_SUCCESS` sets the items; `GIF_PICKER_QUERY` keeps them).
    pub shown_search: Option<String>,
    /// The pictures the panel drew in its last render (the view open now): kept in memory while the GIF tab is open
    /// (`memory_trim`).
    pub shown: std::cell::RefCell<std::collections::HashSet<String>>,
    /// Whether the GifProviderSwitcher dropdown beside the search bar is open.
    pub provider_menu_open: bool,
}

/// Prefix used on network fetch keys so out-of-order responses from a previous GIF provider are dropped cleanly.
const PROVIDER_FETCH_PREFIX: &str = "gifs-p:";

#[derive(Debug, PartialEq, Eq)]
pub(super) enum ProviderFetchKey {
    Current(String),
    Stale,
    Other,
}

/// Unwraps a provider-tagged GIF fetch key (`"gifs-p:<provider>:<canonical>"`), dropping stale responses from
/// an earlier provider selection while keeping canonical `"gifs:*"` cache keys intact.
pub(super) fn unwrap_provider_fetch_key(key: &str) -> ProviderFetchKey {
    unwrap_provider_fetch_key_for(key, super::plugin_hooks::gif_provider_key())
}

fn unwrap_provider_fetch_key_for(key: &str, active_provider: &str) -> ProviderFetchKey {
    let Some(rest) = key.strip_prefix(PROVIDER_FETCH_PREFIX) else {
        return ProviderFetchKey::Other;
    };
    let Some((provider, canonical)) = rest.split_once(':') else {
        return ProviderFetchKey::Stale;
    };
    if provider == active_provider {
        ProviderFetchKey::Current(canonical.to_owned())
    } else {
        ProviderFetchKey::Stale
    }
}

/// The filter of module 649529 for the Favorites view: the query lower-cased without `-`, `_` and spaces, found in
/// the favourite's address lower-cased without `-` and `_`.
pub(crate) fn favorites_matching(
    favorites: Vec<dc_proto::frecency::FavoriteGif>,
    query: &str,
) -> Vec<dc_proto::frecency::FavoriteGif> {
    if query.is_empty() {
        return favorites;
    }
    let wanted: String = query
        .to_lowercase()
        .chars()
        .filter(|c| !matches!(c, '-' | '_' | ' '))
        .collect();
    favorites
        .into_iter()
        .filter(|favorite| {
            let url: String = favorite
                .url
                .to_lowercase()
                .chars()
                .filter(|c| !matches!(c, '-' | '_'))
                .collect();
            url.contains(&wanted)
        })
        .collect()
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Gif {
    pub id: String,
    pub url: String,
    pub picture: String,
    /// Full-resolution source (`gif_src`) when `picture` is a compact preview (e.g. `tinywebp`), used on demand by
    /// `GifMaker` and `image_crop`.
    pub full_picture: Option<String>,
    pub width: f32,
    pub height: f32,
}

impl Gif {
    /// Full-resolution image address (`gif_src` when distinct from the preview, else `picture`).
    pub(crate) fn full_picture_url(&self) -> &str {
        self.full_picture.as_deref().unwrap_or(&self.picture)
    }
}

/// Target payload for the official GIF Favorite Star button (`439401` / `343552`).
/// `format`: `1` = `GIF_TYPE_IMAGE` (animated GIF/WebP), `2` = `GIF_TYPE_VIDEO` (GIFV embed).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct FavoriteTarget {
    pub url: String,
    pub src: String,
    pub width: u32,
    pub height: u32,
    pub format: u32,
}

fn is_decodable_image_url(url: &str) -> bool {
    let Some(path) = url.split(['?', '#']).next() else {
        return false;
    };
    let lower = path.to_ascii_lowercase();
    [".webp", ".gif", ".png", ".jpg", ".jpeg"]
        .iter()
        .any(|ext| lower.ends_with(ext))
}

fn is_webm_url(url: &str) -> bool {
    url.split(['?', '#'])
        .next()
        .is_some_and(|path| path.to_ascii_lowercase().ends_with(".webm"))
}

/// One result of `/gifs/search` or `/gifs/trending-gifs`.
/// Prefers a decodable image `src` (compact `tinywebp`), rejecting `.webm` and preferring a decodable image `gif_src`
/// over `.mp4` so recorded `media_format=webm` fixtures and plugin providers never render blank tiles.
pub(crate) fn gifs_of(body: &Value) -> Vec<Gif> {
    body.as_array()
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            let src = entry["src"].as_str().filter(|s| !s.is_empty());
            let gif_src = entry["gif_src"].as_str().filter(|s| !s.is_empty());
            let picture = src
                .filter(|s| is_decodable_image_url(s))
                .or_else(|| gif_src.filter(|g| is_decodable_image_url(g)))
                .or_else(|| gif_src.filter(|g| !is_webm_url(g)))
                .or_else(|| src.filter(|s| !is_webm_url(s)))?;
            let full_picture = gif_src
                .filter(|g| !is_webm_url(g) && *g != picture)
                .map(str::to_owned);
            Some(Gif {
                id: entry["id"].as_str()?.to_owned(),
                url: entry["url"].as_str()?.to_owned(),
                picture: picture.to_owned(),
                full_picture,
                width: entry["width"].as_f64().unwrap_or(1.) as f32,
                height: entry["height"].as_f64().unwrap_or(1.) as f32,
            })
        })
        .collect()
}

/// A query string value, percent-encoded byte by byte outside the unreserved set.
pub(super) fn encode_query(value: &str) -> String {
    value
        .bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (byte as char).to_string()
            }
            b' ' => "+".to_owned(),
            _ => format!("%{byte:02X}"),
        })
        .collect()
}

/// Rewrites Tenor/Giphy full-resolution media URLs to compact preview assets so picker tiles load fast.
pub(crate) fn preview_gif_url(src: &str) -> String {
    let (base, suffix) = match src.find(['?', '#']) {
        Some(index) => (&src[..index], &src[index..]),
        None => (src, ""),
    };
    // A favourite saved from a chat GIFV names Discord's media proxy (`images-ext-N.discordapp.net/external/<sig>/
    // https/media.tenor.com/...mp4`). The proxy's signature covers the address, so the preview is asked of the
    // provider itself; the proxy's own query (its size) belongs to the proxy and is dropped.
    if let Some((_, rest)) = base.split_once(".discordapp.net/external/")
        && let Some((_, target)) = rest.split_once("/https/")
        && (target.starts_with("media.tenor.com/")
            || target.starts_with("c.tenor.com/")
            || target.starts_with("media1.tenor.com/")
            || target.contains(".giphy.com/media/"))
    {
        let direct = format!("https://{target}");
        let preview = preview_gif_url(&direct);
        if preview != direct {
            return preview;
        }
    }
    if (base.contains("//media.tenor.com/")
        || base.contains("//c.tenor.com/")
        || base.contains("//media1.tenor.com/"))
        && let Some((dir, file)) = base.rsplit_once('/')
        && let Some((prefix, id_seg)) = dir.rsplit_once('/')
        && id_seg.len() > 5
        && matches!(
            &id_seg[id_seg.len() - 5..],
            "AAAAC" | "AAAPo" | "AAAPs" | "AAAP1" | "AAAP3" | "AAAAd" | "AAAAe"
        )
    {
        let stem = file.rsplit_once('.').map_or(file, |(s, _)| s);
        if !stem.is_empty() {
            return format!(
                "{prefix}/{}AAAAM/{stem}.gif{suffix}",
                &id_seg[..id_seg.len() - 5]
            );
        }
    }
    if base.contains(".giphy.com/media/") {
        for tail in ["/giphy.gif", "/giphy.mp4", "/giphy.webp"] {
            if let Some(prefix) = base.strip_suffix(tail) {
                return format!("{prefix}/200w.webp{suffix}");
            }
        }
    }
    src.to_owned()
}

/// Whether a tile's picture address names an MP4 (a GIFV favourite whose source has no GIF preview, such as a
/// Discord media proxy address). Its image is only the first frame, so the tile plays the clip over it.
pub(crate) fn is_mp4_picture(url: &str) -> bool {
    url.split(['?', '#'])
        .next()
        .is_some_and(|path| path.to_ascii_lowercase().ends_with(".mp4"))
}

/// The address a tile's picture is fetched from: the image proxy's GIFs as animated WebP (module 884037 `b`), and with
/// the start cache on, Tenor and Giphy files as their compact previews.
fn runtime_gif_url(src: &str) -> String {
    let src = if super::start_cache::enabled() {
        preview_gif_url(src)
    } else {
        src.to_owned()
    };
    super::cdn::picker_picture_url(&src)
}

/// Two 230px columns: each GIF goes under the shorter one, scaled to the column width, 12px apart.
/// Module 884037 `render`: the line in place of an empty list, by view. Favorites with nothing matching the search
/// read `ZH4o6l`; a search answered with nothing reads `5dX4UM`; Trending, or a search still on its way, shows none.
pub(crate) fn no_results_key(
    empty: bool,
    view: Option<&GifView>,
    answered: impl Fn(&str) -> bool,
) -> Option<&'static str> {
    if !empty {
        return None;
    }
    match view? {
        GifView::Favorites => Some("ZH4o6l"),
        GifView::Search(query) if answered(query) => Some("5dX4UM"),
        _ => None,
    }
}

/// The tiles to ask for this frame, given each tile's place when its picture is missing (`None`: it has it): those in
/// or within `LOAD_AHEAD` views of the list's view, the ones in view first, then by distance from it.
fn request_order(tiles: &[Option<(f32, f32)>], scroll_top: f32, view: f32) -> Vec<usize> {
    // Before the list's first frame its view is not measured: as `tile_near_view`, a panel's height.
    let view = if view > 0. { view } else { 400. };
    let distance = |top: f32, height: f32| {
        if top + height < scroll_top {
            scroll_top - (top + height)
        } else if top > scroll_top + view {
            top - (scroll_top + view)
        } else {
            0.
        }
    };
    let mut near: Vec<(usize, f32)> = tiles
        .iter()
        .enumerate()
        .filter_map(|(index, tile)| {
            let (top, height) = (*tile)?;
            tile_near_view(top, height, scroll_top, view).then(|| (index, distance(top, height)))
        })
        .collect();
    // A stable sort: tiles as far from the view keep the list's order.
    near.sort_by(|a, b| a.1.total_cmp(&b.1));
    near.into_iter().map(|(index, _)| index).collect()
}

/// Whether a tile `top`..`top + height` of the list is in its view or within `LOAD_AHEAD` views of it, with the list
/// scrolled to `scroll_top` and `view` tall (before the first frame, when the view is not known yet, 400).
pub(crate) fn tile_near_view(top: f32, height: f32, scroll_top: f32, view: f32) -> bool {
    let view = if view > 0. { view } else { 400. };
    top + height >= scroll_top - LOAD_AHEAD * view && top <= scroll_top + (1. + LOAD_AHEAD) * view
}

pub(crate) fn masonry(gifs: &[Gif], count: usize, width: f32) -> Vec<(usize, f32, f32)> {
    let mut columns = vec![0f32; count];
    gifs.iter()
        .map(|gif| {
            let column = (0..count)
                .min_by(|&a, &b| columns[a].total_cmp(&columns[b]))
                .unwrap_or(0);
            let height = width * gif.height / gif.width.max(1.);
            let top = columns[column];
            columns[column] += height + GAP;
            (column, top, height)
        })
        .collect()
}

impl Root {
    fn gifs_slot(&self, target: GifPickerTarget) -> Option<&Gifs> {
        match target {
            GifPickerTarget::SendToChat => self.gifs.as_ref(),
            GifPickerTarget::PickForCrop => self.image_crop.gif_picker(),
        }
    }

    fn gifs_slot_mut(&mut self, target: GifPickerTarget) -> Option<&mut Gifs> {
        match target {
            GifPickerTarget::SendToChat => self.gifs.as_mut(),
            GifPickerTarget::PickForCrop => self
                .image_crop
                .select
                .as_mut()
                .and_then(|select| select.gif_picker.as_mut()),
        }
    }

    pub(super) fn new_gifs_state(
        &self,
        target: GifPickerTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Gifs {
        let search = cx.new(|cx| {
            let mut editor = Editor::new(editor_style(), cx);
            // `GIF_PICKER_QUERY` follows every change of the field, deleting included: a shortened query searches
            // again, and an emptied one returns to the front page.
            editor.set_reports_all_edits(true);
            // Not in the pinned client: GifProviderSwitcher's provider (`plugin_hooks/gif_provider_switcher.rs`).
            editor.set_placeholder(gif_search_placeholder());
            editor
        });
        let events = cx.subscribe_in(&search, window, move |this, editor, event: &EditorEvent, window, cx| {
            match event {
                EditorEvent::Edited => {
                    let query = editor.read(cx).text().trim().to_owned();
                    if query.is_empty() {
                        this.show_gif_view_for(target, GifView::Categories, cx);
                    } else {
                        this.type_gif_search_for(target, query, cx);
                    }
                }
                EditorEvent::Submit(text) => {
                    editor.update(cx, |editor, _| editor.set_text(text));
                }
                EditorEvent::Cancel => match target {
                    GifPickerTarget::SendToChat => this.picker = None,
                    GifPickerTarget::PickForCrop => {
                        this.image_crop_escape(window, cx);
                    }
                },
            }
            cx.notify();
        });
        let favorites_search = cx.new(|cx| {
            let mut editor = Editor::new(editor_style(), cx);
            editor.set_placeholder(dc_intl::t("+Kakw+").to_owned());
            editor
        });
        let favorites_events = cx.subscribe_in(
            &favorites_search,
            window,
            move |this, editor, event: &EditorEvent, window, cx| {
                match event {
                    EditorEvent::Submit(text) => {
                        editor.update(cx, |editor, _| editor.set_text(text));
                    }
                    // `backToFrontPage`: Escape leaves a result view for the front page.
                    EditorEvent::Cancel => this.back_to_gif_categories(target, window, cx),
                    EditorEvent::Edited => {}
                }
                cx.notify();
            },
        );
        Gifs {
            view: GifView::Categories,
            search,
            favorites_search,
            _events: events,
            _favorites_events: favorites_events,
            categories_scroll: gpui::ScrollHandle::new(),
            results_scroll: gpui::ScrollHandle::new(),
            search_edits: 0,
            shown_search: None,
            shown: Default::default(),
            provider_menu_open: false,
        }
    }

    /// Invalidates cached GIF categories, trending lists, searches, and cover images when the active
    /// GifProviderSwitcher provider changes (either from the in-picker dropdown or Settings).
    pub(super) fn sync_gif_provider_cache(&mut self, cx: &mut Context<Self>) -> bool {
        let active = super::plugin_hooks::gif_provider_key();
        if self.gif_cache_provider == Some(active) {
            return false;
        }
        let had_previous = self.gif_cache_provider.is_some();
        self.gif_cache_provider = Some(active);
        if !had_previous {
            return false;
        }
        self.fetched.retain(|key, _| !key.starts_with("gifs:"));
        self.fetch_failures
            .retain(|key, _| !key.starts_with("gifs:"));
        self.images
            .retain(|key, _| key != "gif:trending-preview" && !key.starts_with("gif-category:"));
        self.requested
            .retain(|key| key != "gif:trending-preview" && !key.starts_with("gif-category:"));
        let placeholder = gif_search_placeholder();
        for target in [GifPickerTarget::SendToChat, GifPickerTarget::PickForCrop] {
            if let Some(gifs) = self.gifs_slot_mut(target) {
                gifs.provider_menu_open = false;
                gifs.shown_search = None;
                gifs.search_edits += 1;
                gifs.categories_scroll.set_offset(gpui::point(px(0.), px(0.)));
                gifs.results_scroll.set_offset(gpui::point(px(0.), px(0.)));
                let search = gifs.search.clone();
                let placeholder = placeholder.clone();
                search.update(cx, |editor, _| editor.set_placeholder(placeholder));
            }
        }
        true
    }

    /// Switches the active GifProviderSwitcher provider directly from the GIF picker dropdown and
    /// immediately reloads categories and the currently open view (Trending or Search).
    pub(super) fn switch_gif_provider(
        &mut self,
        target: GifPickerTarget,
        provider_key: &str,
        cx: &mut Context<Self>,
    ) {
        if let Some(gifs) = self.gifs_slot_mut(target) {
            gifs.provider_menu_open = false;
        }
        if super::plugin_hooks::gif_provider_key() == provider_key {
            cx.notify();
            return;
        }
        super::plugin_hooks::set_gif_provider(provider_key);
        self.sync_gif_provider_cache(cx);
        self.ensure_gif_categories_fetched();
        if let Some(view) = self.gifs_slot(target).map(|gifs| gifs.view.clone()) {
            match view {
                GifView::Trending => self.show_gif_view_for(target, GifView::Trending, cx),
                GifView::Search(query) => {
                    self.show_gif_view_for(target, GifView::Search(query), cx);
                }
                _ => cx.notify(),
            }
        } else {
            cx.notify();
        }
    }

    pub(super) fn ensure_gif_categories_fetched(&mut self) {
        if !self.fetched.contains_key(TRENDING_KEY) {
            self.gif_fetch(
                TRENDING_KEY.to_owned(),
                "/gifs/trending?locale=en-US&media_format=tinywebp".to_owned(),
                crate::plugins::gif_provider::Ask::Categories,
            );
        }
    }

    /// Clears the search bar, cancels any pending debounced search, returns to `Categories`, and refocuses search.
    pub(super) fn back_to_gif_categories(
        &mut self,
        target: GifPickerTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let search = if let Some(gifs) = self.gifs_slot_mut(target) {
            gifs.provider_menu_open = false;
            gifs.search_edits += 1;
            gifs.shown_search = None;
            gifs.results_scroll.set_offset(gpui::point(px(0.), px(0.)));
            gifs.search.clone()
        } else {
            return;
        };
        search.update(cx, |editor, _| editor.set_text(""));
        self.show_gif_view_for(target, GifView::Categories, cx);
        let handle = gpui::Focusable::focus_handle(search.read(cx), cx);
        window.focus(&handle, cx);
    }

    pub(super) fn ensure_gifs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sync_gif_provider_cache(cx);
        if let Some(gifs) = self.gifs.as_mut() {
            gifs.view = GifView::Categories;
            gifs.provider_menu_open = false;
            gifs.search_edits += 1;
            gifs.shown_search = None;
            gifs.categories_scroll = gpui::ScrollHandle::new();
            gifs.results_scroll = gpui::ScrollHandle::new();
            let placeholder = gif_search_placeholder();
            gifs.search.update(cx, |editor, _| {
                editor.set_text("");
                editor.set_placeholder(placeholder);
            });
            gifs.favorites_search.update(cx, |editor, _| {
                editor.set_text("");
                editor.set_placeholder(dc_intl::t("+Kakw+").to_owned());
            });
        }
        if self.gifs.is_none() {
            self.gifs = Some(self.new_gifs_state(GifPickerTarget::SendToChat, window, cx));
        }
        self.ensure_gif_categories_fetched();
        self.request_image(
            "gif:favorites".to_owned(),
            runtime_gif_url(FAVORITES_PICTURE),
        );
        if let Some(favorite) = self.favorite_gif_list().last() {
            self.request_image(
                format!("gif:{}", favorite.url),
                runtime_gif_url(&favorite.src),
            );
        }
        // Not in the pinned client: BetterGifPicker (Vencord `src/plugins/betterGifPicker`) opens the picker on
        // Favorites (`state={resultType:"Favorites"}`) instead of the front page.
        if initial_gif_view(false, crate::plugin_on!("BetterGifPicker")) == GifView::Favorites
            && self
                .gifs
                .as_ref()
                .is_some_and(|gifs| gifs.view == GifView::Categories)
        {
            self.show_gif_view_for(GifPickerTarget::SendToChat, GifView::Favorites, cx);
        }
        if let Some(gifs) = self.gifs.as_ref() {
            window.focus(&gpui::Focusable::focus_handle(gifs.search.read(cx), cx), cx);
        }
    }

    /// The favourite GIFs: this session's list once it changed, else the account's settings as fetched.
    pub(super) fn favorite_gif_list(&self) -> Vec<dc_proto::frecency::FavoriteGif> {
        if let Some(list) = self.favorite_gifs.as_ref() {
            return list.clone();
        }
        self.fetched
            .get(super::actions::FRECENCY_KEY)
            .and_then(|body| body["settings"].as_str())
            .map(dc_proto::frecency::favorite_gifs)
            .unwrap_or_default()
    }

    #[cfg(feature = "capture")]
    pub(crate) fn seed_gif_favorite(
        &mut self,
        url: &str,
        width: u32,
        height: u32,
        cx: &mut Context<Self>,
    ) {
        self.seed_gif_favorite_as(url, url, 1, (width, height), true, cx);
    }

    /// A favourite as the account would store it: the page or file `url` it is keyed by, the `src` drawn, and the
    /// format (1 picture, 2 video), `size` its width and height. Memory only.
    #[cfg(feature = "capture")]
    pub(crate) fn seed_gif_favorite_as(
        &mut self,
        url: &str,
        src: &str,
        format: u32,
        (width, height): (u32, u32),
        request: bool,
        cx: &mut Context<Self>,
    ) {
        let list = self.favorite_gifs.get_or_insert_with(Vec::new);
        list.push(dc_proto::frecency::FavoriteGif {
            url: url.to_owned(),
            src: src.to_owned(),
            format,
            width,
            height,
            order: list.len() as u32,
        });
        // `request` false: the list changed the way the account's settings arriving would, with nothing asked.
        if request {
            self.request_image(format!("gif:{url}"), runtime_gif_url(src));
        }
        cx.notify();
    }

    /// Each frame: when the favourites cover tile differs from the one last seen (the account's settings arrived after
    /// the picker opened, another device changed them, or a new favourite was added), only that single cover tile is
    /// fetched eagerly for the Categories card. Individual favourite tiles load in viewport order via `gif_results()`.
    pub(super) fn prepare_gif_favorites(&mut self) {
        if self.gifs.is_none() {
            return;
        }
        let list = self.favorite_gif_list();
        let cover = list
            .last()
            .map(|favorite| (favorite.url.clone(), favorite.src.clone()));
        let stamp: Vec<(String, String)> = cover.iter().cloned().collect();
        if !super::changed(&mut self.prepared.gif_favorites, stamp) {
            return;
        }
        if let Some((url, src)) = cover {
            self.request_image(format!("gif:{url}"), runtime_gif_url(&src));
        }
    }

    /// Whether the account's frecency settings (favourite GIFs and stickers) have arrived. Their writers send a
    /// whole list that replaces the account's, so a list built before the fetch answered (or after it failed)
    /// would erase every favourite the account holds.
    pub(super) fn frecency_arrived(&self) -> bool {
        self.fetched
            .get(super::actions::FRECENCY_KEY)
            .is_some_and(|body| body["settings"].is_string())
    }

    /// The Favorites view's tiles: the favourites that match "Search Favorites".
    fn favorites_shown(&self, cx: &gpui::App) -> Vec<Gif> {
        let query = self
            .gifs
            .as_ref()
            .map(|gifs| gifs.favorites_search.read(cx).text().to_owned())
            .unwrap_or_default();
        let kept: std::collections::HashSet<String> =
            favorites_matching(self.favorite_gif_list(), &query)
                .into_iter()
                .map(|favorite| favorite.url)
                .collect();
        self.favorites_as_gifs()
            .into_iter()
            .filter(|gif| kept.contains(&gif.url))
            .collect()
    }

    fn favorites_as_gifs(&self) -> Vec<Gif> {
        self.favorite_gif_list()
            .into_iter()
            .rev()
            .map(|favorite| Gif {
                id: favorite.url.clone(),
                url: favorite.url,
                picture: favorite.src,
                full_picture: None,
                width: favorite.width.max(1) as f32,
                height: favorite.height.max(1) as f32,
            })
            .collect()
    }

    /// Whether `url` is currently in the account's favorite GIFs (`439401` / `497685`).
    pub(super) fn is_favorite_gif(&self, url: &str) -> bool {
        self.favorite_gif_list().iter().any(|item| item.url == url)
    }

    /// Toggles a chat/lightbox GIF or GIFV in the account's favorite GIFs (`439401` / `497685`),
    /// persisting through `PATCH /users/@me/settings-proto/2`.
    pub(super) fn toggle_favorite_gif_target(
        &mut self,
        target: &FavoriteTarget,
        cx: &mut Context<Self>,
    ) {
        if self.favorite_gifs.is_none() && !self.frecency_arrived() {
            return;
        }
        let favorite = dc_proto::frecency::FavoriteGif {
            url: target.url.clone(),
            format: target.format,
            src: target.src.clone(),
            width: target.width.max(1),
            height: target.height.max(1),
            order: 0,
        };
        let list = dc_proto::frecency::toggle_favorite_gif(self.favorite_gif_list(), favorite);
        if !crate::storage::settings_writes_blocked() {
            let hide_tooltip = self
                .fetched
                .get(super::actions::FRECENCY_KEY)
                .and_then(|body| body["settings"].as_str())
                .is_some_and(dc_proto::frecency::favorite_gifs_hide_tooltip);
            let patch = dc_proto::frecency::favorite_gifs_patch(&list, hide_tooltip);
            let _ = self.requests.send(Request::Rest {
                key: None,
                method: reqwest::Method::PATCH,
                route: "/users/@me/settings-proto/2".to_owned(),
                body: Some(json!({"settings": patch})),
            });
        }
        self.favorite_gifs = Some(list);
        cx.notify();
    }

    /// Official chat/media GIF Favorite Star overlay button (module 439401 `GifFavoriteButton`,
    /// module 343552, CSS `gifFavoriteButton_cT9zhv` / `gifFavoriteButton_YUQhib`).
    pub(super) fn gif_favorite_button(
        &self,
        id: String,
        media_group: SharedString,
        target: FavoriteTarget,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let favorite = self.is_favorite_gif(&target.url);
        let tip_text = if favorite {
            dc_intl::t!("5/NS74")
        } else {
            dc_intl::t!("nIH0v8")
        };
        let button_group = SharedString::from(format!("{id}-btn"));
        let tip_key = format!("{id}-tip");
        let button = div()
            .id(SharedString::from(id))
            .parity("gif-favorite-button")
            .group(button_group.clone())
            .p(px(6.))
            .rounded(px(5.))
            .bg(color("--background-base-low"))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .opacity(0.)
            .group_hover(media_group, |style| style.opacity(1.))
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |this, _, _, cx| {
                this.toggle_favorite_gif_target(&target, cx);
                cx.stop_propagation();
            }))
            .child(
                icon(
                    if favorite {
                        "gif_favorite_filled"
                    } else {
                        "gif_favorite"
                    },
                    20.,
                    if favorite {
                        "--yellow-300"
                    } else {
                        "--icon-strong"
                    },
                )
                .group_hover(button_group, |style| {
                    style.text_color(color("--yellow-300"))
                }),
            );
        div()
            .absolute()
            .top(px(8.))
            .right(px(8.))
            .child(self.with_tip(
                tip_key,
                super::tooltip::Tip::text(tip_text, super::tooltip::Side::Top),
                button,
                cx,
            ))
            .into_any_element()
    }

    /// `toggle` in module 497685: the GIF joins the favourites or leaves them, and the whole message goes to the
    /// account's frecency settings (the server replaces `favorite_gifs` as one).
    fn toggle_favorite_gif(&mut self, gif: &Gif, cx: &mut Context<Self>) {
        let video = is_mp4_picture(&gif.picture) || is_webm_url(&gif.picture);
        let target = FavoriteTarget {
            url: gif.url.clone(),
            src: gif.picture.clone(),
            width: gif.width.round() as u32,
            height: gif.height.round() as u32,
            format: if video { 2 } else { 1 },
        };
        self.toggle_favorite_gif_target(&target, cx);
    }

    /// Pictures for a GIF answer that just arrived: initial batch of category covers and the trending preview; remaining
    /// category covers and result tiles ask for their pictures as they approach the viewport.
    pub(super) fn request_gif_images(&mut self, key: &str) {
        let Some(body) = self.fetched.get(key).cloned() else {
            return;
        };
        let mut wanted: Vec<(String, String)> = Vec::new();
        if key == TRENDING_KEY {
            for (name, src) in body["categories"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|entry| {
                    let name = entry["name"].as_str()?;
                    let src = entry["src"].as_str()?;
                    (!is_webm_url(src)).then_some((name, src))
                })
                .take(EAGER_CATEGORY_COVERS)
            {
                wanted.push((format!("gif-category:{name}"), runtime_gif_url(src)));
            }
            for gif in gifs_of(&json!([body["gifs"][0].clone()])) {
                wanted.push((format!("gif:{}", gif.id), runtime_gif_url(&gif.picture)));
            }
        } else if let Some(query) = key.strip_prefix(SEARCH_PREFIX) {
            super::memory_trim::touch_gif_search_key(key);
            for target in [GifPickerTarget::SendToChat, GifPickerTarget::PickForCrop] {
                if let Some(gifs) = self.gifs_slot_mut(target)
                    && gifs.view == GifView::Search(query.to_owned())
                {
                    // The result tiles ask for their own pictures as they come into view (`gif_results`).
                    gifs.shown_search = Some(query.to_owned());
                }
            }
        }
        for (image, url) in wanted {
            self.request_image(image, url);
        }
    }

    /// Capture only: how each favourite of the account is stored and whether its picture arrived (hosts and file
    /// kinds only, no full addresses).
    #[cfg(feature = "capture")]
    pub(crate) fn gif_favorites_report(&self) -> String {
        let shape = |url: &str| {
            let parsed = reqwest::Url::parse(url).ok();
            let host = parsed
                .as_ref()
                .and_then(|url| url.host_str().map(str::to_owned))
                .unwrap_or_else(|| "?".to_owned());
            let ext = parsed
                .as_ref()
                .and_then(|url| url.path().rsplit('.').next().map(str::to_owned))
                .unwrap_or_default();
            format!("{host} .{ext}")
        };
        let arrived = self.frecency_arrived();
        let list = self.favorite_gif_list();
        let rows: Vec<String> = list
            .iter()
            .enumerate()
            .map(|(index, favorite)| {
                let picture = self
                    .images
                    .get(&format!("gif:{}", favorite.url))
                    .map(|image| format!("{:?} {} bytes", image.format, image.bytes().len()))
                    .unwrap_or_else(|| "no picture".to_owned());
                format!(
                    "#{index} format {} {}x{} src {} url {} -> {picture}",
                    favorite.format,
                    favorite.width,
                    favorite.height,
                    shape(&favorite.src),
                    shape(&favorite.url)
                )
            })
            .collect();
        format!(
            "frecency arrived {arrived}; {} favourites | {}",
            list.len(),
            rows.join(" | ")
        )
    }

    /// What the GIF answers and pictures are, for the capture log: the media each entry names, and for every picture
    /// held its format, size and whether it carries animation.
    #[cfg(feature = "capture")]
    pub(crate) fn gif_report(&self) -> String {
        let mut out = String::new();
        let ext = |url: &str| {
            url.split(['?', '#'])
                .next()
                .and_then(|path| path.rsplit('.').next())
                .unwrap_or("?")
                .to_owned()
        };
        if let Some(body) = self.fetched.get(TRENDING_KEY) {
            let first = &body["categories"][0];
            out += &format!(
                "category src={} preview src={} gif_src={}; ",
                ext(first["src"].as_str().unwrap_or("")),
                ext(body["gifs"][0]["src"].as_str().unwrap_or("")),
                ext(body["gifs"][0]["gif_src"].as_str().unwrap_or("")),
            );
        }
        for key in [TRENDING_GIFS_KEY] {
            if let Some(body) = self.fetched.get(key) {
                let first = &body[0];
                out += &format!(
                    "results src={} gif_src={}; ",
                    ext(first["src"].as_str().unwrap_or("")),
                    ext(first["gif_src"].as_str().unwrap_or("")),
                );
            }
        }
        let mut pictures: Vec<_> = self
            .images
            .iter()
            .filter(|(key, _)| key.starts_with("gif:") || key.starts_with("gif-category:"))
            .collect();
        pictures.sort_by_key(|(key, _)| key.as_str());
        for (key, image) in pictures.into_iter().take(8) {
            let bytes = image.bytes();
            let animated = bytes.windows(4).take(400).any(|w| w == b"ANIM")
                || (bytes.starts_with(b"GIF8") && bytes.windows(11).any(|w| w == b"NETSCAPE2.0"));
            out += &format!(
                "{key}: {:?} {} bytes animated={animated}; ",
                image.format(),
                bytes.len()
            );
        }
        out
    }

    /// Writes the GIF pictures held to `dir`, for looking at them outside the app.
    #[cfg(feature = "capture")]
    pub(crate) fn gif_dump(&self, dir: &std::path::Path) -> usize {
        let mut count = 0;
        for (key, image) in &self.images {
            if key.starts_with("gif:") || key.starts_with("gif-category:") {
                let name = key.replace([':', '/'], "_");
                if std::fs::write(dir.join(format!("{name}.webp")), image.bytes()).is_ok() {
                    count += 1;
                }
            }
        }
        count
    }

    /// Capture only: the tiles of the view shown that have a picture drawn, the tiles in it, and when the view last
    /// changed.
    #[cfg(feature = "capture")]
    pub(crate) fn gif_tiles_drawn(
        &self,
        cx: &gpui::App,
    ) -> (usize, usize, Option<std::time::Instant>) {
        let (_, list) = self.current_gifs_for(GifPickerTarget::SendToChat, cx);
        // The last query's tiles kept while this one is on its way are not this query's.
        let list = match self.gifs.as_ref().map(|gifs| &gifs.view) {
            Some(GifView::Search(query))
                if !self
                    .fetched
                    .contains_key(&format!("{SEARCH_PREFIX}{query}")) =>
            {
                Vec::new()
            }
            _ => list,
        };
        let drawn = list
            .iter()
            .filter(|gif| {
                self.images
                    .get(&format!("gif:{}", gif.id))
                    .is_some_and(|image| {
                        !super::gif_tiles::animated(image.bytes())
                            || self
                                .gif_tiles
                                .borrow()
                                .drawn_on_screen(&format!("gif-result:{}", gif.id))
                    })
            })
            .count();
        let since = VIEW_CHANGED.lock().ok().and_then(|at| *at);
        (drawn, list.len(), since)
    }

    /// A search typed (module 497685 `$P`): `GIF_PICKER_QUERY` at once (the view names the query, the last answer's
    /// tiles stay), the request once the typing has rested for 250 ms (`debounce(y, 250)`), so the words on the way
    /// to the query are never asked for.
    fn type_gif_search_for(
        &mut self,
        target: GifPickerTarget,
        query: String,
        cx: &mut Context<Self>,
    ) {
        #[cfg(feature = "capture")]
        if target == GifPickerTarget::SendToChat
            && let Ok(mut at) = VIEW_CHANGED.lock()
        {
            *at = Some(std::time::Instant::now());
        }
        if target == GifPickerTarget::SendToChat
            && super::plugin_hooks::equi_tweaks::gif_picker_typing()
        {
            self.notify_typing();
        }
        let Some(gifs) = self.gifs_slot_mut(target) else {
            return;
        };
        gifs.search_edits += 1;
        let edit = gifs.search_edits;
        gifs.view = GifView::Search(query.clone());
        gifs.results_scroll.set_offset(gpui::point(px(0.), px(0.)));
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(SEARCH_DEBOUNCE_MS))
                .await;
            let _ = this.update(cx, |this, cx| {
                let current = this.gifs_slot(target).is_some_and(|gifs| {
                    gifs.search_edits == edit && gifs.view == GifView::Search(query.clone())
                });
                if current {
                    this.show_gif_view_for(target, GifView::Search(query), cx);
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn show_gif_view_for(&mut self, target: GifPickerTarget, view: GifView, cx: &mut Context<Self>) {
        #[cfg(feature = "capture")]
        if target == GifPickerTarget::SendToChat
            && let Ok(mut at) = VIEW_CHANGED.lock()
        {
            *at = Some(std::time::Instant::now());
        }
        // `GIF_PICKER_QUERY` with an empty query clears the results: the next search starts from none.
        if view == GifView::Categories
            && let Some(gifs) = self.gifs_slot_mut(target)
        {
            gifs.shown_search = None;
        }
        match &view {
            GifView::Trending if !self.fetched.contains_key(TRENDING_GIFS_KEY) => {
                self.gif_fetch(
                    TRENDING_GIFS_KEY.to_owned(),
                    format!(
                        "/gifs/trending-gifs?media_format=tinywebp&locale=en-US&limit={SEARCH_LIMIT}"
                    ),
                    crate::plugins::gif_provider::Ask::Trending,
                );
            }
            GifView::Search(query) => {
                let key = format!("{SEARCH_PREFIX}{query}");
                super::memory_trim::touch_gif_search_key(&key);
                if !self.fetched.contains_key(&key) {
                    let encoded = encode_query(query);
                    self.gif_fetch(
                        key,
                        format!(
                            "/gifs/search?q={encoded}&media_format=tinywebp&locale=en-US&limit={SEARCH_LIMIT}"
                        ),
                        crate::plugins::gif_provider::Ask::Search(query.clone()),
                    );
                }
            }
            _ => {}
        }
        if let Some(gifs) = self.gifs_slot_mut(target) {
            gifs.view = view;
        }
        cx.notify();
    }

    fn current_gifs_for(&self, target: GifPickerTarget, cx: &gpui::App) -> (String, Vec<Gif>) {
        match self.gifs_slot(target).map(|gifs| gifs.view.clone()) {
            Some(GifView::Favorites) => (String::new(), self.favorites_shown(cx)),
            Some(GifView::Trending) => (
                String::new(),
                self.fetched
                    .get(TRENDING_GIFS_KEY)
                    .map(gifs_of)
                    .unwrap_or_default(),
            ),
            Some(GifView::Search(query)) => {
                let list = self
                    .fetched
                    .get(&format!("{SEARCH_PREFIX}{query}"))
                    .or_else(|| {
                        let shown = self.gifs_slot(target)?.shown_search.as_ref()?;
                        self.fetched.get(&format!("{SEARCH_PREFIX}{shown}"))
                    })
                    .map(gifs_of)
                    .unwrap_or_default();
                (query, list)
            }
            Some(GifView::Collection(name)) => {
                let query = self
                    .gifs_slot(target)
                    .map(|gifs| gifs.favorites_search.read(cx).text().to_owned())
                    .unwrap_or_default();
                let list = self
                    .gif_collection_entries(&name, &query)
                    .into_iter()
                    .map(|(id, url, src, w, h)| Gif {
                        id,
                        url,
                        picture: src,
                        full_picture: None,
                        width: w as f32,
                        height: h as f32,
                    })
                    .collect();
                (String::new(), list)
            }
            _ => (String::new(), Vec::new()),
        }
    }

    /// A GIF answer asked of Discord, or of GifProviderSwitcher's provider while it is on
    /// (`plugin_hooks/gif_provider_switcher.rs`).
    fn gif_fetch(&mut self, key: String, route: String, ask: crate::plugins::gif_provider::Ask) {
        let active = super::plugin_hooks::gif_provider_key();
        self.gif_cache_provider = Some(active);
        let tagged_key = format!("{PROVIDER_FETCH_PREFIX}{active}:{key}");
        match super::plugin_hooks::gif_provider() {
            Some(provider) => {
                let _ = self.requests.send(Request::GifProvider {
                    key: tagged_key,
                    provider,
                    ask,
                    limit: SEARCH_LIMIT,
                });
            }
            None => {
                let _ = self.requests.send(Request::Fetch {
                    key: tagged_key,
                    route,
                });
            }
        }
    }

    /// `selectGIF`: analytics-side `POST /gifs/select`, then the GIF's page URL as a message.
    fn send_gif(&mut self, gif: &Gif, query: &str, cx: &mut Context<Self>) {
        let Some(channel) = self.channel else {
            return;
        };
        // Not in the pinned client: the GifPaste plugin (Vencord `src/plugins/gifPaste`) puts the GIF's link and a
        // space in the composer instead of sending it, and closes the picker.
        if crate::plugin_on!("GifPaste") {
            let text = format!("{} ", gif.url);
            self.composer
                .update(cx, |composer, cx| composer.insert(&text, cx));
            self.picker = None;
            cx.notify();
            return;
        }
        // Not in the pinned client: GifProviderSwitcher shares with its provider instead
        // (`plugin_hooks/gif_provider_switcher.rs`).
        if let Some(provider) = super::plugin_hooks::gif_provider() {
            let _ = self.requests.send(Request::GifProvider {
                key: String::new(),
                provider,
                ask: crate::plugins::gif_provider::Ask::Share {
                    id: gif.id.clone(),
                    query: query.to_owned(),
                },
                limit: 0,
            });
        } else {
            let _ = self.requests.send(Request::Rest {
                key: None,
                method: reqwest::Method::POST,
                route: "/gifs/select".to_owned(),
                body: Some(json!({"id": gif.id, "q": query})),
            });
        }
        self.start_local_gif(channel, gif.url.clone());
        self.picker = None;
        cx.notify();
    }

    fn gif_tile(
        &self,
        (target, tile_width): (GifPickerTarget, f32),
        (id, label): (String, String),
        picture: Option<(String, std::sync::Arc<gpui::Image>)>,
        (blurple, trending): (bool, bool),
        window: &Window,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        if let Some((key, _)) = &picture {
            self.note_gif_shown(target, key);
        }
        let group = SharedString::from(format!("{id}-group"));
        div()
            .id(SharedString::from(id))
            .group(group.clone())
            .relative()
            .w(px(tile_width))
            .h(px(110.))
            .rounded(px(5.))
            .overflow_hidden()
            .cursor_pointer()
            .bg(color("--background-mod-subtle"))
            .children(
                picture
                    .map(|(key, image)| self.gif_art(&key, image, (tile_width, 110.), window, cx)),
            )
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .rounded(px(5.))
                    .border_1()
                    .border_color(gpui::transparent_black())
                    // `categoryFadeBlurple`: brand at 0.8; `categoryFade`: black at 0.72.
                    .bg(if blurple {
                        gpui::rgba(0x5865f2cc)
                    } else {
                        gpui::rgba(0x000000b8)
                    })
                    .group_hover(group, |style| {
                        style.border_color(color("--border-strong")).bg(if blurple {
                            gpui::rgba(0x5865f2e6)
                        } else {
                            gpui::rgba(0x000000d6)
                        })
                    }),
            )
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(4.))
                    .when(trending, |this| {
                        this.child(icon("gif_trending", 20., "--white"))
                    })
                    .child(
                        div()
                            .text_size(px(16.))
                            .line_height(px(16.))
                            .font_weight(FontWeight(600.))
                            .text_color(color("--white"))
                            .child(label),
                    ),
            )
    }

    fn gif_categories(
        &self,
        config: &GifPickerConfig,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let prefix = config.id_prefix;
        let target = config.target;
        let fetched = self.fetched.contains_key(TRENDING_KEY);
        let body = self
            .fetched
            .get(TRENDING_KEY)
            .cloned()
            .unwrap_or(Value::Null);
        let categories: Vec<(String, String)> = body["categories"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|entry| {
                Some((
                    entry["name"].as_str()?.to_owned(),
                    entry["src"].as_str()?.to_owned(),
                ))
            })
            .collect();
        let preview = gifs_of(&json!([body["gifs"][0].clone()]))
            .into_iter()
            .next();
        let (columns, tile_width) = gif_grid_metrics(config.panel_width, config.max_cols);
        let (show_collections, show_favorites, show_standard) = category_tile_flags(
            config.hide_favorites,
            super::plugin_hooks::gif_collections::only_show_collections(),
        );
        let mut tiles: Vec<AnyElement> = Vec::new();
        if show_collections {
            for (idx, (col_name, display_name, cover_url)) in
                self.gif_collections_tiles().into_iter().enumerate()
            {
                let cache_key = format!("gif-col:{col_name}");
                let picture = self
                    .images
                    .get(&cache_key)
                    .map(|image| (cache_key.clone(), image.clone()));
                if picture.is_none() && !cover_url.is_empty() {
                    self.want_image(cache_key, runtime_gif_url(&cover_url), cx);
                }
                let open_name = col_name.clone();
                let menu_name = col_name;
                tiles.push(
                    self.gif_tile(
                        (target, tile_width),
                        (format!("{prefix}-collection-{idx}"), display_name),
                        picture,
                        (false, false),
                        window,
                        cx,
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.show_gif_view_for(target, GifView::Collection(open_name.clone()), cx);
                        if let Some(gifs) = this.gifs_slot(target) {
                            let search = gifs.favorites_search.clone();
                            search.update(cx, |editor, _| editor.set_text(""));
                            window.focus(&gpui::Focusable::focus_handle(search.read(cx), cx), cx);
                        }
                    }))
                    .on_mouse_up(
                        gpui::MouseButton::Right,
                        cx.listener(move |this, event: &gpui::MouseUpEvent, _, cx| {
                            this.context.gc_collection = Some(menu_name.clone());
                            this.open_context_menu(
                                super::context_menu::Target::PickerGifCollection,
                                event.position,
                                cx,
                            );
                            cx.stop_propagation();
                        }),
                    )
                    .into_any_element(),
                );
            }
        }
        let categories_scroll = self
            .gifs_slot(target)
            .map(|gifs| gifs.categories_scroll.clone())
            .unwrap_or_default();
        if show_standard && !fetched && categories.is_empty() {
            for idx in 0..(columns * CATEGORY_SKELETON_ROWS) {
                tiles.push(
                    div()
                        .id(SharedString::from(format!(
                            "{prefix}-category-skeleton-{idx}"
                        )))
                        .w(px(tile_width))
                        .h(px(110.))
                        .rounded(px(5.))
                        .bg(color("--background-mod-subtle"))
                        .opacity(0.65)
                        .into_any_element(),
                );
            }
        } else if show_standard {
            if let Some(gif) = preview.as_ref() {
                let key = format!("gif:{}", gif.id);
                if !self.images.contains_key(&key) {
                    self.want_image(key, runtime_gif_url(&gif.picture), cx);
                }
            }
            if show_favorites {
                tiles.push(
                    self.gif_tile(
                        (target, tile_width),
                        (
                            format!("{prefix}-favorites"),
                            dc_intl::t("y3LQCG").to_owned(),
                        ),
                        self.favorite_gif_list()
                            .last()
                            .and_then(|favorite| {
                                let key = format!("gif:{}", favorite.url);
                                Some((key.clone(), self.images.get(&key)?.clone()))
                            })
                            .or_else(|| {
                                Some((
                                    "gif:favorites".to_owned(),
                                    self.images.get("gif:favorites")?.clone(),
                                ))
                            }),
                        (true, false),
                        window,
                        cx,
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.show_gif_view_for(target, GifView::Favorites, cx);
                        // `autoFocus` on "Search Favorites", empty each time the view opens.
                        if let Some(gifs) = this.gifs_slot(target) {
                            let search = gifs.favorites_search.clone();
                            search.update(cx, |editor, _| editor.set_text(""));
                            window.focus(&gpui::Focusable::focus_handle(search.read(cx), cx), cx);
                        }
                    }))
                    .into_any_element(),
                );
            }
            tiles.push(
                self.gif_tile(
                    (target, tile_width),
                    (
                        format!("{prefix}-trending"),
                        dc_intl::t("H6zNFz").to_owned(),
                    ),
                    preview.as_ref().and_then(|gif| {
                        let key = format!("gif:{}", gif.id);
                        Some((key.clone(), self.images.get(&key)?.clone()))
                    }),
                    (false, true),
                    window,
                    cx,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.show_gif_view_for(target, GifView::Trending, cx);
                }))
                .into_any_element(),
            );
            let leading = tiles.len();
            let (scroll_top, view_height) = (
                -f32::from(categories_scroll.offset().y),
                f32::from(categories_scroll.bounds().size.height),
            );
            let row_stride = 110. + GAP;
            let missing: Vec<Option<(f32, f32)>> = categories
                .iter()
                .enumerate()
                .map(|(index, (name, src))| {
                    let key = format!("gif-category:{name}");
                    (!self.images.contains_key(&key) && !is_webm_url(src)).then(|| {
                        let row = (leading + index) / columns;
                        (row as f32 * row_stride, 110.)
                    })
                })
                .collect();
            for index in request_order(&missing, scroll_top, view_height) {
                let (name, src) = &categories[index];
                self.want_image(format!("gif-category:{name}"), runtime_gif_url(src), cx);
            }
            for (name, _) in categories {
                let query = name.clone();
                tiles.push(
                    self.gif_tile(
                        (target, tile_width),
                        (format!("{prefix}-category-{name}"), name.clone()),
                        self.images
                            .get(&format!("gif-category:{name}"))
                            .map(|image| (format!("gif-category:{name}"), image.clone())),
                        (false, false),
                        window,
                        cx,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let query = query.clone();
                        if let Some(gifs) = this.gifs_slot(target) {
                            gifs.search.update(cx, |editor, _| editor.set_text(&query));
                        }
                        this.show_gif_view_for(target, GifView::Search(query), cx);
                    }))
                    .into_any_element(),
                );
            }
        }
        div()
            .relative()
            .size_full()
            .child(
                div()
                    .id(SharedString::from(format!("{prefix}-categories")))
                    .size_full()
                    .track_scroll(&categories_scroll)
                    .overflow_y_scroll()
                    .p(px(12.))
                    .flex()
                    .flex_wrap()
                    .gap(px(GAP))
                    .children(tiles),
            )
            // Masonry `297778.f` with `fade: true` (`thin_tqapBM fade_tqapBM`).
            .child(super::scrollbar::thin_vertical_fade(categories_scroll))
            .into_any_element()
    }

    /// Module 537652 in `noResults_H8nOze` (the full height): the line centred, 14px medium, `--primary-400` in a
    /// dark theme (`wrapper_fGpd5-`).
    fn gifs_no_results(key: &'static str) -> AnyElement {
        div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .text_size(px(14.))
            .font_weight(FontWeight(500.))
            .text_color(color("--primary-400"))
            .child(dc_intl::t(key))
            .into_any_element()
    }

    /// `emptyHints_H8nOze`: three 160.7px cells, each a 148.7 x 160 card with 20px padding and 6px around it.
    fn favorites_hints() -> AnyElement {
        let card = |text: &'static str, star: bool| {
            div().w(px(160.67)).h(px(172.)).p(px(6.)).child(
                div()
                    .relative()
                    .size_full()
                    .rounded(px(5.))
                    .bg(gpui::rgba(0x97979f14))
                    .p(px(20.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_center()
                    .text_size(px(15.))
                    .line_height(px(24.))
                    .text_color(color("--text-default"))
                    .when(star, |this| {
                        this.child(div().absolute().top(px(6.)).right(px(6.)).child(icon(
                            "gif_favorite_filled",
                            29.,
                            "--status-warning",
                        )))
                    })
                    .child(div().w_full().child(text)),
            )
        };
        div()
            .id("gif-favorites-hints")
            .size_full()
            .overflow_y_scroll()
            .p(px(6.))
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_wrap()
                    .child(card(
                        "Click the star in the corner of a gif to favorite it",
                        true,
                    ))
                    .child(card("Favorites will show up here!", false))
                    .child(card("So uhh\u{2026} maybe go favorite some GIFs?", false)),
            )
            .into_any_element()
    }

    fn gif_results(
        &self,
        config: &GifPickerConfig,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let prefix = config.id_prefix;
        let target = config.target;
        let (query, list) = self.current_gifs_for(target, cx);
        let (columns, tile_width) = gif_grid_metrics(config.panel_width, config.max_cols);
        let placed = masonry(&list, columns, tile_width);
        let favorites = if config.show_favorite_star || !config.hide_favorites {
            self.favorite_gif_list()
        } else {
            Vec::new()
        };
        let height = placed
            .iter()
            .map(|(_, top, height)| top + height)
            .fold(0f32, f32::max);
        let view = self.gifs_slot(target).map(|gifs| gifs.view.clone());
        if favorites.is_empty() && matches!(view, Some(GifView::Favorites)) {
            return Self::favorites_hints();
        }
        // Module 884037 `render`: no results in Favorites ("No favorite GIFs match your search."), or a search whose
        // answer for this very query came back empty ("No GIFs match your search."); Trending shows nothing.
        let answered = |query: &str| {
            self.fetched
                .contains_key(&format!("{SEARCH_PREFIX}{query}"))
        };
        if let Some(key) = no_results_key(list.is_empty(), view.as_ref(), answered) {
            return Self::gifs_no_results(key);
        }
        if list.is_empty() && matches!(view, Some(GifView::Collection(_))) {
            return div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(14.))
                .text_color(color("--text-muted"))
                .child("No GIFs in this collection yet.")
                .into_any_element();
        }
        let scroll = self
            .gifs_slot(target)
            .map(|gifs| gifs.results_scroll.clone())
            .unwrap_or_default();
        let grid_w = columns as f32 * tile_width + (columns - 1) as f32 * GAP;
        let loading = list.is_empty()
            && match view.as_ref() {
                Some(GifView::Trending) => !self.fetched.contains_key(TRENDING_GIFS_KEY),
                Some(GifView::Search(q)) => !answered(q),
                _ => false,
            };
        if loading {
            let skeleton_placed = skeleton_masonry(&RESULT_SKELETON_HEIGHTS, columns);
            let skeleton_h = skeleton_placed
                .iter()
                .map(|(_, top, h)| top + h)
                .fold(0f32, f32::max);
            return div()
                .relative()
                .size_full()
                .child(
                    div()
                        .id(SharedString::from(format!("{prefix}-results-skeleton")))
                        .size_full()
                        .overflow_hidden()
                        .p(px(12.))
                        .child(div().relative().w(px(grid_w)).h(px(skeleton_h)).children(
                            skeleton_placed.into_iter().enumerate().map(
                                |(idx, (column, top, h))| {
                                    div()
                                        .id(SharedString::from(format!(
                                            "{prefix}-skeleton-{idx}"
                                        )))
                                        .absolute()
                                        .left(px(column as f32 * (tile_width + GAP)))
                                        .top(px(top))
                                        .w(px(tile_width))
                                        .h(px(h))
                                        .rounded(px(5.))
                                        .bg(color("--background-mod-muted"))
                                        .opacity(0.65)
                                },
                            ),
                        )),
                )
                .into_any_element();
        }
        // Module 884037's masonry list mounts the tiles in and near its view, and only those load. The view is the
        // scroll's last bounds (the panel's list height before the first frame).
        let (scroll_top, view_height) = (
            -f32::from(scroll.offset().y),
            f32::from(scroll.bounds().size.height),
        );

        // The missing pictures are asked for in view first, then outward: the lane serves them in that order.
        let missing: Vec<Option<(f32, f32)>> = list
            .iter()
            .zip(&placed)
            .map(|(gif, (_, top, height))| {
                (!self.images.contains_key(&format!("gif:{}", gif.id))).then_some((*top, *height))
            })
            .collect();
        for index in request_order(&missing, scroll_top, view_height) {
            let gif = &list[index];
            self.want_image(format!("gif:{}", gif.id), runtime_gif_url(&gif.picture), cx);
        }
        let light = super::theme() == dc_tokens::Theme::Light;
        let show_star = config.show_favorite_star;
        let tiles: Vec<AnyElement> = list
            .iter()
            .zip(placed)
            .map(|(gif, (column, top, height))| {
                let image_key = format!("gif:{}", gif.id);
                let picture = self.images.get(&image_key).cloned();
                if picture.is_some() {
                    self.note_gif_shown(target, &image_key);
                }
                let art = picture.map(|image| {
                    self.gif_art(
                        &format!("gif-result:{}", gif.id),
                        image,
                        (tile_width, height),
                        window,
                        cx,
                    )
                });
                let shown = runtime_gif_url(&gif.picture);
                let video = is_mp4_picture(&shown).then(|| {
                    self.picker_inline_video(
                        &gif.id,
                        &shown,
                        (tile_width.round() as u32, height.round() as u32),
                        cx,
                    )
                });
                let chosen = gif.clone();
                let chosen_id = gif.id.clone();
                let starred = gif.clone();
                let link = gif.url.clone();
                let picked = (
                    gif.picture.clone(),
                    gif.full_picture_url().to_owned(),
                    image_key,
                    (gif.width, gif.height),
                );
                let in_collection = matches!(view, Some(GifView::Collection(_)));
                let query = query.clone();
                let favorite = show_star && favorites.iter().any(|known| known.url == gif.url);
                let group = SharedString::from(format!("{prefix}-group-{}", gif.id));
                div()
                    .id(SharedString::from(format!("{prefix}-{}", gif.id)))
                    .group(group.clone())
                    .absolute()
                    .left(px(column as f32 * (tile_width + GAP)))
                    .top(px(top))
                    .w(px(tile_width))
                    .h(px(height))
                    .rounded(px(5.))
                    .overflow_hidden()
                    .cursor_pointer()
                    .bg(color("--background-mod-subtle"))
                    .hover(move |style| {
                        style.shadow(vec![
                            super::shadow_border_in(light),
                            super::shadow_low_in(light),
                        ])
                    })
                    .children(art)
                    .children(video)
                    .when(show_star, |this| {
                        this.child({
                            // `gifFavoriteButton_cT9zhv` (module 439401/47299): `--background-base-low`, 5 radius, 6
                            // padding round the 20 star; the star is `--icon-strong`, and `--yellow-300` when the GIF
                            // is a favourite (`selected`) or the button is hovered. 4 from the top and right, shown on
                            // the tile's hover.
                            let button_group =
                                SharedString::from(format!("{prefix}-favorite-group-{}", gif.id));
                            div()
                                .id(SharedString::from(format!("{prefix}-favorite-{}", gif.id)))
                                .group(button_group.clone())
                                .absolute()
                                .top(px(4.))
                                .right(px(4.))
                                .size(px(32.))
                                .rounded(px(5.))
                                .bg(color("--background-base-low"))
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .when(!favorite, |this| {
                                    this.opacity(0.)
                                        .group_hover(group, |style| style.opacity(1.))
                                })
                                .child(
                                    icon(
                                        if favorite {
                                            "gif_favorite_filled"
                                        } else {
                                            "gif_favorite"
                                        },
                                        20.,
                                        if favorite {
                                            "--yellow-300"
                                        } else {
                                            "--icon-strong"
                                        },
                                    )
                                    .group_hover(button_group, |style| {
                                        style.text_color(color("--yellow-300"))
                                    }),
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.toggle_favorite_gif(&starred, cx);
                                    cx.stop_propagation();
                                }))
                        })
                    })
                    // Not in the pinned client: GifProviderSwitcher's source badge
                    // (`plugin_hooks/gif_provider_switcher.rs`).
                    .children(
                        super::plugin_hooks::gif_provider_badge(&gif.id, &gif.url).map(|label| {
                            div()
                                .absolute()
                                .bottom(px(6.))
                                .left(px(6.))
                                .px(px(8.))
                                .rounded_full()
                                // `--badge-background-brand` / `--badge-text-brand` of the client mod's Badge are not
                                // tokens of the pinned client (they would draw nothing); its primary badge's are used.
                                .bg(color("--badge-primary-background"))
                                .text_color(color("--badge-primary-text"))
                                .text_size(px(12.))
                                .line_height(px(16.))
                                .font_weight(FontWeight(700.))
                                .child(label.to_uppercase())
                        }),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| match target {
                        GifPickerTarget::SendToChat => this.send_gif(&chosen, &query, cx),
                        GifPickerTarget::PickForCrop => this.pick_crop_gif(&chosen, cx),
                    }))
                    // `handleContextMenu` of module 884037: the `gif-picker` menu (module 400017) with the GIF's link.
                    .when(target == GifPickerTarget::SendToChat, |this| {
                        this.on_mouse_up(
                            gpui::MouseButton::Right,
                            cx.listener(move |this, event: &gpui::MouseUpEvent, _, cx| {
                                this.context.gif_link = Some(link.clone());
                                this.context.gc_gif = Some((
                                    link.clone(),
                                    picked.0.clone(),
                                    picked.3.0.round().max(1.) as u32,
                                    picked.3.1.round().max(1.) as u32,
                                ));
                                // Not in the pinned client: GifMaker's Edit GIF (`plugin_hooks/gif_maker.rs`).
                                super::plugin_hooks::gif_maker_picker(
                                    &picked.1,
                                    picked.2.clone(),
                                    picked.3,
                                );
                                let menu_target = if in_collection {
                                    this.context.gc_item_id = Some(chosen_id.clone());
                                    super::context_menu::Target::PickerCollectionGif
                                } else {
                                    this.context.gc_item_id = None;
                                    super::context_menu::Target::PickerGif
                                };
                                this.open_context_menu(menu_target, event.position, cx);
                                cx.stop_propagation();
                            }),
                        )
                    })
                    .into_any_element()
            })
            .collect();
        div()
            .relative()
            .size_full()
            .child(
                div()
                    .id(SharedString::from(format!("{prefix}-results")))
                    .size_full()
                    .track_scroll(&scroll)
                    .overflow_y_scroll()
                    .p(px(12.))
                    .child(
                        div()
                            .relative()
                            .w(px(grid_w))
                            .h(px(height))
                            .children(tiles),
                    ),
            )
            .child(super::scrollbar::thin_vertical_fade(scroll))
            .into_any_element()
    }

    /// Records that the panel drew the picture `key` this render.
    fn note_gif_shown(&self, target: GifPickerTarget, key: &str) {
        if let Some(gifs) = self.gifs_slot(target) {
            gifs.shown.borrow_mut().insert(key.to_owned());
        }
    }

    /// `container_rfDq2B` for the chat expression picker's GIFs tab.
    pub(super) fn gif_panel(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let outer_width = self
            .picker
            .as_ref()
            .map_or(super::picker::PICKER_WIDTH, |picker| picker.width);
        let border = if self.picker.as_ref().is_some_and(|picker| {
            matches!(picker.target, super::picker::Target::InventoryReply(_))
        }) {
            0.
        } else {
            2.
        };
        let config = GifPickerConfig {
            id_prefix: "gif",
            panel_width: (outer_width - border).max(1.),
            max_cols: usize::MAX,
            hide_favorites: false,
            show_favorite_star: true,
            transparent_content_bg: false,
            heading_color: "--text-strong",
            top_padding: 0.,
            target: GifPickerTarget::SendToChat,
        };
        self.gif_panel_with(&config, window, cx)
    }

    /// Reusable `GIFPicker` (`container_rfDq2B`, module 649529): header (search bar with optional back arrow
    /// and clear button, or back arrow and view heading) with bottom `--border-subtle` rule over the masonry grid.
    pub(super) fn gif_panel_with(
        &self,
        config: &GifPickerConfig,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let target = config.target;
        let prefix = config.id_prefix;
        let Some(gifs) = self.gifs_slot(target) else {
            return div().into_any_element();
        };
        gifs.shown.borrow_mut().clear();
        let view = gifs.view.clone();
        let search = gifs.search.clone();
        let favorites_search = gifs.favorites_search.clone();
        let provider_menu_open = gifs.provider_menu_open;
        let show_provider_switcher = super::plugin_hooks::gif_provider_switcher_on();
        let header_bg = super::settings::client_theme::solid("--background-surface-high");
        let provider_dropdown = |height: f32, cx: &mut Context<Self>| -> AnyElement {
            let active_key = super::plugin_hooks::gif_provider_key();
            let active_label = super::plugin_hooks::gif_provider_label();
            let menu_surface =
                super::settings::client_theme::solid("--background-surface-higher");
            div()
                .relative()
                .flex_none()
                .child(
                    div()
                        .id(SharedString::from(format!("{prefix}-provider-trigger")))
                        .h(px(height))
                        .px(px(12.))
                        .rounded(px(8.))
                        .border_1()
                        .border_color(color(if provider_menu_open {
                            "--input-border-active"
                        } else {
                            "--input-border-default"
                        }))
                        .hover(|style| style.border_color(color("--input-border-hover")))
                        .bg(color("--input-background-default"))
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| {
                            cx.stop_propagation();
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            if let Some(gifs) = this.gifs_slot_mut(target) {
                                gifs.provider_menu_open = !gifs.provider_menu_open;
                            }
                            cx.notify();
                        }))
                        .child(
                            div()
                                .text_size(px(14.))
                                .line_height(px(20.))
                                .font_weight(FontWeight(500.))
                                .text_color(color("--text-default"))
                                .child(active_label),
                        )
                        .child(icon(
                            if provider_menu_open {
                                "discover_select_chevron_up"
                            } else {
                                "discover_select_chevron"
                            },
                            14.,
                            "--icon-subtle",
                        )),
                )
                .when(provider_menu_open, |wrap| {
                    wrap.child(
                        gpui::deferred(
                            div()
                                .id(SharedString::from(format!("{prefix}-provider-menu")))
                                .occlude()
                                .absolute()
                                .top(px(height + 4.))
                                .right(px(0.))
                                .w(px(136.))
                                .p(px(4.))
                                .rounded(px(8.))
                                .border_1()
                                .border_color(color("--border-subtle"))
                                .bg(menu_surface)
                                .shadow(vec![super::shadow_high()])
                                .flex()
                                .flex_col()
                                .gap(px(2.))
                                .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| {
                                    cx.stop_propagation();
                                })
                                .on_mouse_down_out(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    if let Some(gifs) = this.gifs_slot_mut(target) {
                                        gifs.provider_menu_open = false;
                                    }
                                    cx.notify();
                                }))
                                .children(super::plugin_hooks::GIF_PROVIDER_OPTIONS.iter().map(
                                    |&(opt_key, opt_label)| {
                                        let selected = opt_key == active_key;
                                        div()
                                            .id(SharedString::from(format!(
                                                "{prefix}-provider-opt-{opt_key}"
                                            )))
                                            .h(px(34.))
                                            .px(px(10.))
                                            .rounded(px(6.))
                                            .when(selected, |row| {
                                                row.bg(color("--background-mod-subtle"))
                                            })
                                            .hover(|row| {
                                                row.bg(color("--background-mod-normal"))
                                            })
                                            .cursor_pointer()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| {
                                                cx.stop_propagation();
                                            })
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                cx.stop_propagation();
                                                this.switch_gif_provider(target, opt_key, cx);
                                            }))
                                            .child(
                                                div()
                                                    .text_size(px(14.))
                                                    .line_height(px(20.))
                                                    .font_weight(FontWeight(if selected {
                                                        600.
                                                    } else {
                                                        500.
                                                    }))
                                                    .text_color(color(if selected {
                                                        "--text-strong"
                                                    } else {
                                                        "--text-muted"
                                                    }))
                                                    .child(opt_label),
                                            )
                                            .when(selected, |row| {
                                                row.child(
                                                    div()
                                                        .size(px(18.))
                                                        .rounded_full()
                                                        .bg(color("--control-primary-background-default"))
                                                        .flex()
                                                        .items_center()
                                                        .justify_center()
                                                        .child(icon(
                                                            "select_check",
                                                            12.,
                                                            "--white",
                                                        )),
                                                )
                                            })
                                    },
                                )),
                        )
                        .with_priority(5),
                    )
                })
                .into_any_element()
        };
        let back_button = |this: &Self, cx: &mut Context<Self>| {
            let back_id = SharedString::from(format!("{prefix}-back"));
            let button = div()
                .id(back_id.clone())
                .group(back_id.clone())
                .w(px(24.))
                .h(px(28.))
                .cursor_pointer()
                .flex()
                .items_center()
                .justify_center()
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.back_to_gif_categories(target, window, cx);
                }))
                .child(
                    icon("gif_back", 24., "--text-muted")
                        .group_hover(back_id, |style| style.text_color(color("--text-default"))),
                );
            this.with_tip(
                format!("{prefix}-back-tip"),
                super::tooltip::Tip::text(dc_intl::t("13/7kX"), super::tooltip::Side::Top),
                button,
                cx,
            )
            .mr(px(8.))
            .flex_none()
        };
        // The search bar (`h.I`, module 683438) of the front page, Search view, and Favorites header.
        let search_bar = |editor: Entity<Editor>,
                          probe: Option<&'static str>,
                          clear_id: String,
                          clear_action: ClearAction,
                          cx: &mut Context<Self>| {
            let focused = gpui::Focusable::focus_handle(editor.read(cx), cx).is_focused(window);
            let has_text = !editor.read(cx).text().is_empty();
            let clear_group = SharedString::from(format!("{clear_id}-group"));
            div()
                .when_some(probe, |this, name| this.parity_with_border(name, 1.))
                .h(px(40.))
                .px(px(4.))
                .rounded(px(8.))
                .border_1()
                .border_color(color(if focused {
                    "--input-border-active"
                } else {
                    "--input-border-default"
                }))
                .when(!focused, |this| {
                    this.hover(|style| style.border_color(color("--input-border-hover")))
                })
                .bg(color("--input-background-default"))
                .flex()
                .items_center()
                .gap(px(4.))
                .child(
                    div()
                        .size(px(30.))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(icon("gif_search", 18., "--icon-default")),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .when(!has_text, |this| this.pr(px(8.)))
                        .child(editor),
                )
                .when(has_text, |this| {
                    this.child(
                        div()
                            .id(SharedString::from(clear_id))
                            .group(clear_group.clone())
                            .size(px(30.))
                            .flex_none()
                            .rounded(px(4.))
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icon("circle_x_small", 16., "--icon-subtle").group_hover(
                                clear_group,
                                |style| style.text_color(color("--icon-strong")),
                            ))
                            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| {
                                cx.stop_propagation();
                            })
                            .on_click(cx.listener(move |this, _, window, cx| match clear_action {
                                ClearAction::BackToCategories(target) => {
                                    this.back_to_gif_categories(target, window, cx);
                                }
                                ClearAction::ClearFavorites => {
                                    if let Some(gifs) = this.gifs.as_ref() {
                                        let fav = gifs.favorites_search.clone();
                                        fav.update(cx, |editor, _| editor.set_text(""));
                                        let handle =
                                            gpui::Focusable::focus_handle(fav.read(cx), cx);
                                        window.focus(&handle, cx);
                                    }
                                    cx.notify();
                                }
                            })),
                    )
                })
        };
        let is_chat = target == GifPickerTarget::SendToChat;
        let has_favorites = !config.hide_favorites && !self.favorite_gif_list().is_empty();
        let header = match &view {
            GifView::Trending | GifView::Favorites | GifView::Collection(_) => {
                let is_col = matches!(view, GifView::Collection(_));
                let with_search = (view == GifView::Favorites && has_favorites) || is_col;
                let with_provider = view == GifView::Trending && show_provider_switcher;
                let title = match &view {
                    GifView::Favorites => dc_intl::t("y3LQCG").to_owned(),
                    GifView::Collection(col_name) => crate::plugins::gif_collections::strip_prefix(
                        col_name,
                        &super::plugin_hooks::gif_collections::collection_prefix(),
                    ),
                    _ => dc_intl::t("H6zNFz").to_owned(),
                };
                div()
                    .when(!with_search && !with_provider, |this| this.h(px(41.)))
                    .px(px(16.))
                    .pb(px(12.))
                    .border_b_1()
                    .border_color(color("--border-subtle"))
                    .bg(header_bg)
                    .flex()
                    .items_center()
                    // `backButton_rfDq2B`: 24x28 with 8px right margin, `--text-muted` (hovered `--text-default`).
                    .child(back_button(self, cx))
                    .child(
                        // `favoritesHeader_rfDq2B`: the title (`ml(8.)` = 16px total after back arrow) and,
                        // while any are kept, "Search Favorites", 24 apart, filling the row.
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .flex()
                            .items_center()
                            .when(with_provider, |this| this.justify_between())
                            .when(!with_provider, |this| this.gap(px(24.)))
                            .child(
                                div()
                                    .ml(px(8.))
                                    .flex_none()
                                    .text_size(px(16.))
                                    .line_height(px(20.))
                                    .font_weight(FontWeight(600.))
                                    .text_color(color(config.heading_color))
                                    .child(title),
                            )
                            .when(with_search, |this| {
                                this.child(
                                    search_bar(
                                        favorites_search,
                                        is_chat.then_some("gif-favorites-search"),
                                        format!("{prefix}-favorites-search-clear"),
                                        ClearAction::ClearFavorites,
                                        cx,
                                    )
                                    .flex_1()
                                    .min_w(px(0.)),
                                )
                            })
                            .when(with_provider, |this| {
                                this.child(provider_dropdown(32., cx))
                            })
                            .when(
                                view == GifView::Favorites
                                    && has_favorites
                                    && super::plugin_hooks::save_favorite_gifs::show_toolbox_button(
                                    ),
                                |this| {
                                    this.child(
                                        super::plugin_hooks::action_chip(
                                            "gifs-export-btn",
                                            "Save GIFs",
                                            false,
                                            false,
                                        )
                                        .on_click(
                                            cx.listener(|this, _, _, cx| {
                                                this.save_favorite_gifs_export(cx);
                                            }),
                                        ),
                                    )
                                },
                            ),
                    )
                    .into_any_element()
            }
            GifView::Search(_) => div()
                .px(px(16.))
                .pb(px(12.))
                .border_b_1()
                .border_color(color("--border-subtle"))
                .bg(header_bg)
                .flex()
                .items_center()
                .child(back_button(self, cx))
                .child(
                    search_bar(
                        search,
                        is_chat.then_some("gif-search"),
                        format!("{prefix}-search-clear"),
                        ClearAction::BackToCategories(target),
                        cx,
                    )
                    .flex_1()
                    .min_w(px(0.)),
                )
                .when(show_provider_switcher, |this| {
                    this.child(div().ml(px(8.)).child(provider_dropdown(40., cx)))
                })
                .into_any_element(),
            GifView::Categories => div()
                .px(px(16.))
                .pb(px(12.))
                .border_b_1()
                .border_color(color("--border-subtle"))
                .bg(header_bg)
                .when(show_provider_switcher, |this| {
                    this.flex().items_center().gap(px(8.))
                })
                .child(
                    search_bar(
                        search,
                        is_chat.then_some("gif-search"),
                        format!("{prefix}-search-clear"),
                        ClearAction::BackToCategories(target),
                        cx,
                    )
                    .when(show_provider_switcher, |bar| bar.flex_1().min_w(px(0.))),
                )
                .when(show_provider_switcher, |this| {
                    this.child(provider_dropdown(40., cx))
                })
                .into_any_element(),
        };
        let content = match view {
            GifView::Categories => self.gif_categories(config, window, cx),
            _ => self.gif_results(config, window, cx),
        };
        div()
            .flex_1()
            .min_h(px(0.))
            .w_full()
            .when(config.top_padding > 0., |this| {
                this.pt(px(config.top_padding))
            })
            .flex()
            .flex_col()
            .bg(header_bg)
            .child(header)
            .child(
                div()
                    .flex_1()
                    .min_h(px(0.))
                    .when(!config.transparent_content_bg, |this| {
                        this.bg(super::settings::client_theme::solid(
                            "--background-base-lower",
                        ))
                    })
                    .child(content),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_lists_say_why() {
        let search = GifView::Search("cat".to_owned());
        assert_eq!(
            no_results_key(true, Some(&GifView::Favorites), |_| false),
            Some("ZH4o6l")
        );
        assert_eq!(
            no_results_key(true, Some(&search), |_| true),
            Some("5dX4UM")
        );
        assert_eq!(no_results_key(true, Some(&search), |_| false), None);
        assert_eq!(
            no_results_key(true, Some(&GifView::Trending), |_| true),
            None
        );
        assert_eq!(no_results_key(false, Some(&search), |_| true), None);
        assert_eq!(dc_intl::t("5dX4UM"), "No GIFs match your search.");
    }

    /// Module 649529: the query loses `-`, `_` and spaces, the address `-` and `_`, both lower-cased.
    #[test]
    fn favorites_search_matches_the_address_loosely() {
        let favorite = |url: &str| dc_proto::frecency::FavoriteGif {
            url: url.to_owned(),
            src: String::new(),
            format: 1,
            width: 1,
            height: 1,
            order: 0,
        };
        let list = vec![
            favorite("https://media1.tenor.com/m/a/meme.gif"),
            favorite("https://media1.tenor.com/m/b/ishowspeed-ishowspeed-phone.gif"),
        ];
        let urls = |query: &str| -> Vec<String> {
            favorites_matching(list.clone(), query)
                .into_iter()
                .map(|favorite| favorite.url)
                .collect()
        };
        assert_eq!(urls("").len(), 2);
        assert_eq!(urls("Speed"), [list[1].url.clone()]);
        assert_eq!(urls("speed phone"), [list[1].url.clone()]);
        assert_eq!(urls("show_speed"), [list[1].url.clone()]);
        assert!(urls("cat").is_empty());
    }

    #[test]
    fn only_mp4_pictures_play_as_clips() {
        assert!(is_mp4_picture(
            "https://media.discordapp.net/external/abc/https/media.tenor.com/xyzAAAPo/dance.mp4?width=200"
        ));
        assert!(is_mp4_picture("https://cdn.example/clip.MP4#t=1"));
        assert!(!is_mp4_picture(
            "https://media.tenor.com/xyzAAAAM/dance.gif"
        ));
        assert!(!is_mp4_picture("https://cdn.example/a.webp?name=x.mp4"));
    }

    #[test]
    fn only_tiles_in_or_near_the_view_load() {
        // A 400 tall view at the top: tiles down to 800 load, the rest wait for the scroll.
        assert!(tile_near_view(0., 120., 0., 400.));
        assert!(tile_near_view(780., 120., 0., 400.));
        assert!(!tile_near_view(801., 120., 0., 400.));
        // Scrolled to 1000: a view above and below.
        assert!(!tile_near_view(400., 120., 1000., 400.));
        assert!(tile_near_view(500., 120., 1000., 400.));
        assert!(tile_near_view(1800., 120., 1000., 400.));
        assert!(!tile_near_view(1801., 120., 1000., 400.));
        // Before the first frame the view counts as 400.
        assert!(tile_near_view(780., 10., 0., 0.));
    }

    #[test]
    fn masonry_fills_the_shorter_column() {
        let gif = |width: f32, height: f32| Gif {
            id: String::new(),
            url: String::new(),
            picture: String::new(),
            full_picture: None,
            width,
            height,
        };
        // 640x370 is 133px tall at 230 wide, as the first tile in the capture.
        let placed = masonry(
            &[gif(640., 370.), gif(498., 324.), gif(600., 338.)],
            2,
            230.,
        );
        assert_eq!(placed[0].0, 0);
        assert_eq!(placed[1].0, 1);
        assert_eq!(placed[2].0, 0);
        assert!((placed[0].2 - 133.).abs() < 0.1);
        assert!((placed[2].1 - 145.).abs() < 0.1);
    }

    #[test]
    fn missing_tiles_in_view_are_asked_for_first_then_outward() {
        // A view of 400 from 1000: one view above and below are loaded ahead.
        let tiles = [
            Some((0., 100.)),    // far above: not asked
            Some((700., 200.)),  // 100 above the view
            Some((1500., 200.)), // 100 below the view
            Some((1100., 200.)), // in view
            None,                // in view, already here
            Some((1300., 200.)), // in view, past its bottom edge
            Some((1900., 100.)), // 500 below the view: not asked
        ];
        assert_eq!(request_order(&tiles, 1000., 400.), vec![3, 5, 1, 2]);
        assert!(request_order(&[None, None], 0., 400.).is_empty());
    }

    #[test]
    fn results_read_the_recorded_shape() {
        let body = json!([{"id": "life-saturday", "url": "https://klipy.com/gifs/life-saturday",
            "src": "a.webm", "gif_src": "a.webp", "width": 640, "height": 370}]);
        let list = gifs_of(&body);
        assert_eq!(list[0].picture, "a.webp");
        assert_eq!(list[0].full_picture, None);
        assert_eq!(list[0].full_picture_url(), "a.webp");
        assert_eq!(list[0].url, "https://klipy.com/gifs/life-saturday");
    }

    #[test]
    fn results_prefer_tinywebp_src_keep_full_gif_src_and_reject_webm() {
        let body = json!([
            {
                "id": "klipy-tiny",
                "url": "https://klipy.com/gifs/life-saturday",
                "src": "https://static.klipy.com/ii/abc/tiny.WEBP?v=1#frag",
                "gif_src": "https://static.klipy.com/ii/abc/full.webp",
                "width": 220,
                "height": 127
            },
            {
                "id": "giphy-mp4",
                "url": "https://giphy.com/gifs/a",
                "src": "https://media.giphy.com/media/a/200.mp4",
                "gif_src": "https://media.giphy.com/media/a/giphy.gif",
                "width": 200,
                "height": 100
            },
            {
                "id": "tenor-webm-only",
                "url": "https://tenor.com/view/only-webm",
                "src": "https://media.tenor.com/x/tiny.webm?c=1",
                "width": 200,
                "height": 100
            },
            {
                "id": "mp4-only",
                "url": "https://example.com/clip",
                "src": "https://cdn.example.com/clip.mp4",
                "width": 200,
                "height": 100
            }
        ]);
        let list = gifs_of(&body);
        assert_eq!(list.len(), 3);
        assert_eq!(
            list[0].picture,
            "https://static.klipy.com/ii/abc/tiny.WEBP?v=1#frag"
        );
        assert_eq!(
            list[0].full_picture.as_deref(),
            Some("https://static.klipy.com/ii/abc/full.webp")
        );
        assert_eq!(list[0].url, "https://klipy.com/gifs/life-saturday");
        // Decodable image `gif_src` is preferred over `.mp4` `src`.
        assert_eq!(
            list[1].picture,
            "https://media.giphy.com/media/a/giphy.gif"
        );
        assert_eq!(list[1].full_picture, None);
        // MP4-only entry is retained for inline clip fallback; webm-only entry is dropped.
        assert_eq!(list[2].id, "mp4-only");
        assert_eq!(list[2].picture, "https://cdn.example.com/clip.mp4");
    }

    #[test]
    fn preview_gif_url_unwraps_discord_proxied_tenor_and_giphy_clips() {
        assert_eq!(
            preview_gif_url(
                "https://images-ext-1.discordapp.net/external/NIrgXb6D/https/media.tenor.com/-Qe8uSRn7lUAAAPo/dance.mp4?width=400&height=300"
            ),
            "https://media.tenor.com/-Qe8uSRn7lUAAAAM/dance.gif"
        );
        assert_eq!(
            preview_gif_url(
                "https://images-ext-2.discordapp.net/external/abc/https/media1.giphy.com/media/v1.x/XYZ/giphy.mp4"
            ),
            "https://media1.giphy.com/media/v1.x/XYZ/200w.webp"
        );
        let other = "https://images-ext-1.discordapp.net/external/abc/https/example.com/clip.mp4";
        assert_eq!(preview_gif_url(other), other);
    }

    #[test]
    fn preview_gif_url_downscales_tenor_and_giphy_and_keeps_other_hosts() {
        assert_eq!(
            preview_gif_url("https://media.tenor.com/abc123AAAAC/wave.gif"),
            "https://media.tenor.com/abc123AAAAM/wave.gif"
        );
        assert_eq!(
            preview_gif_url("https://c.tenor.com/xyzAAAPo/dance.mp4?c=1"),
            "https://c.tenor.com/xyzAAAAM/dance.gif?c=1"
        );
        assert_eq!(
            preview_gif_url("https://media1.tenor.com/m/qrsAAAPs/cat.webm"),
            "https://media1.tenor.com/m/qrsAAAAM/cat.gif"
        );
        for tag in ["AAAP1", "AAAP3", "AAAAd", "AAAAe"] {
            assert_eq!(
                preview_gif_url(&format!("https://media.tenor.com/id{tag}/clip.gif?k=2")),
                "https://media.tenor.com/idAAAAM/clip.gif?k=2"
            );
        }
        assert_eq!(
            preview_gif_url("https://media.giphy.com/media/1TOSaJsWtnhe0/giphy.gif"),
            "https://media.giphy.com/media/1TOSaJsWtnhe0/200w.webp"
        );
        assert_eq!(
            preview_gif_url("https://media2.giphy.com/media/v1.abc/XYZ/giphy.mp4"),
            "https://media2.giphy.com/media/v1.abc/XYZ/200w.webp"
        );
        assert_eq!(
            preview_gif_url("https://media3.giphy.com/media/XYZ/giphy.webp?cid=9"),
            "https://media3.giphy.com/media/XYZ/200w.webp?cid=9"
        );
        assert_eq!(
            preview_gif_url("https://static.klipy.com/gifs/life-saturday.webp"),
            "https://static.klipy.com/gifs/life-saturday.webp"
        );
    }

    #[test]
    fn grid_metrics_match_modal_478_and_chat_496_inner_widths() {
        assert_eq!(gif_grid_metrics(478., 4), (2, 221.));
        assert_eq!(gif_grid_metrics(496., usize::MAX), (2, 230.));
        assert_eq!(gif_grid_metrics(350., 4), (1, 326.));
        assert_eq!(gif_grid_metrics(900., 3), (3, 284.));
    }

    #[test]
    fn hide_favorites_omits_favorites_collections_and_better_gif_picker_redirect() {
        assert_eq!(initial_gif_view(false, false), GifView::Categories);
        assert_eq!(initial_gif_view(false, true), GifView::Favorites);
        assert_eq!(initial_gif_view(true, true), GifView::Categories);
        assert_eq!(initial_gif_view(true, false), GifView::Categories);

        assert_eq!(category_tile_flags(true, false), (false, false, true));
        assert_eq!(category_tile_flags(true, true), (false, false, true));
        assert_eq!(category_tile_flags(false, false), (true, true, true));
        assert_eq!(category_tile_flags(false, true), (true, false, false));
    }

    #[test]
    fn gif_picker_intl_keys_resolve_to_expected_strings() {
        assert_eq!(dc_intl::t("T1Frnm"), "Search Klipy");
        assert_eq!(dc_intl::t("H6zNFz"), "Trending GIFs");
        assert_eq!(dc_intl::t("y3LQCG"), "Favorites");
        assert_eq!(dc_intl::t("+Kakw+"), "Search Favorites");
        assert_eq!(dc_intl::t("5dX4UM"), "No GIFs match your search.");
        assert_eq!(dc_intl::t("13/7kX"), "Back");
    }

    #[test]
    fn result_skeleton_heights_are_bounded_and_balanced_across_two_columns() {
        assert!(
            RESULT_SKELETON_HEIGHTS
                .iter()
                .all(|&h| (120.0..=220.0).contains(&h))
        );
        let placed = skeleton_masonry(&RESULT_SKELETON_HEIGHTS, 2);
        assert_eq!(placed.len(), RESULT_SKELETON_HEIGHTS.len());
        assert_eq!(placed[0].0, 0);
        assert_eq!(placed[1].0, 1);
    }

    #[test]
    fn provider_fetch_keys_drop_stale_responses_and_unwrap_current_ones() {
        assert_eq!(
            unwrap_provider_fetch_key_for("gifs-p:tenor:gifs:search:cats", "tenor"),
            ProviderFetchKey::Current("gifs:search:cats".to_owned())
        );
        assert_eq!(
            unwrap_provider_fetch_key_for("gifs-p:tenor:gifs:trending", "giphy"),
            ProviderFetchKey::Stale
        );
        assert_eq!(
            unwrap_provider_fetch_key_for("gifs-p:klipy:gifs:trending-gifs", "klipy"),
            ProviderFetchKey::Current("gifs:trending-gifs".to_owned())
        );
        assert_eq!(
            unwrap_provider_fetch_key_for("profile:123", "tenor"),
            ProviderFetchKey::Other
        );
    }
}
