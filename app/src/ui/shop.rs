//! The Shop page behind the Shop row of the Home sidebar (the router's `/shop`). The header with its hover menus, the
//! search field, the wishlist button and the Orbs balance live here, together with the answers the pages read; the cards
//! are in `cards`, the Featured and Orbs Shop pages in `featured`, the Browse page in `browse` and the product modal in
//! `modal`. Official modules followed: 971458 (the header and its menus), 685491 (the search field), 253782 (the tab
//! page), 821816 (Browse), 987421 (the card), 110676 (the blocks).
pub(crate) mod art_cache;
mod browse;
pub(in crate::ui) mod cards;
pub(crate) mod checkout;
pub(crate) mod checkout_review;
pub(in crate::ui) mod collections;
pub(super) mod data;
mod deals;
mod deals_view;
mod editor_wishlist;
mod featured;
pub(super) mod marketing;
pub(crate) mod game_server_success;
mod game_servers;
pub(in crate::ui) mod game_shop;
pub(crate) mod gift_cta;
mod modal;
mod search_hint;

use super::discover::{gutter_scrollbar, text};
use super::{Root, color, editor_style, icon};
use crate::ui::motion::Transitions as _;
use crate::{
    editor::{Editor, EditorEvent},
    parity::Parity,
};
use data::{Category, Filters, Home, Product, Sort};
use gpui::{
    AnyElement, Context, Entity, Focusable, IntoElement, ScrollHandle, SharedString, Subscription,
    Window, deferred, div, img, point, prelude::*, px, relative,
};
use std::collections::{HashMap, HashSet};

pub(super) const FETCH_PREFIX: &str = "shop:";
/// The width of the scroller's gutter and the page's left edge in the 1280 window.
const GUTTER: f32 = 8.;
const HEADER: f32 = 49.;
/// The feed's first count and its step (`useState(12)` and `e => e + 12` of module 253782) and the count at which it
/// stops growing and the end-of-feed block shows.
pub(super) const FEED_FIRST: usize = 12;
pub(super) const FEED_MAX: usize = 36;

/// The tabs of the header (`G2` of module 758836) the page can show.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Tab {
    #[default]
    Featured,
    Browse,
    Orbs,
    GameServers,
}

/// The hover menus of the header and the balance popout.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Menu {
    Browse,
    GameShops,
    More,
    #[allow(dead_code)]
    Balance,
}

/// The search placeholder's moving option as the header laid it out: when its 7 seconds began on the motion clock,
/// whether it came back from focus, its words, the gradient's colours and the place it was given.
#[derive(Default)]
struct PlaceholderSlot {
    live: bool,
    since: f64,
    resumed: bool,
    option: String,
    colors: [gpui::Rgba; 3],
    bounds: Option<(gpui::Bounds<gpui::Pixels>, gpui::ContentMask<gpui::Pixels>)>,
    /// The motion-clock time of the pending wake for the next motion.
    wake_at: Option<f64>,
}

#[derive(Default)]
pub(super) struct State {
    pub open: bool,
    /// The desktop Shop button's marketing, as the last `POST_CONNECTION_OPEN` read it (module 457421).
    pub entry_marketing: Option<marketing::EntryMarketing>,
    /// The first active promotions read of the session has settled (module 412260): the button's marketing waits
    /// for it.
    pub promotions_settled: bool,
    pub tab: Tab,
    /// Which header entry the pointer is on, and which menu it is on; a menu stays open while either holds.
    /// The menu that is open, and the menu the pointer is in (the header entry or its popout). A menu opens and
    /// closes 100 ms after the pointer arrives or leaves (`useHoverDelay(100, 100)` of module 971458); the
    /// balance popout opens by click.
    pub menu_open: Option<Menu>,
    pub pointer_in_trigger: Option<Menu>,
    pub pointer_in_menu: Option<Menu>,
    pub menu_seq: u64,
    /// The Game Shops menu: the storefronts that list themselves in the navigation and their applications.
    pub game_shops: Vec<data::GameShop>,
    pub storefront_apps: Vec<String>,
    /// The wishlist page behind the heart button of the header.
    pub wishlist_open: bool,
    /// The wishlist's skus in the order the server listed them.
    pub wishlist_order: Vec<String>,
    pub scroll: ScrollHandle,
    /// The Game Shop page in view: `/shop?tab=game-shops&applicationId=..` (module 980780).
    pub game_shop: Option<game_shop::View>,
    /// The storefronts read for the Game Shop pages, by application id.
    pub storefronts: HashMap<String, game_shop::Storefront>,
    pub search: Option<Entity<Editor>>,
    pub events: Option<Subscription>,
    /// The Featured and Orbs Shop answers, shared with each frame's build instead of copied into it.
    pub home: std::rc::Rc<Home>,
    pub orbs: std::rc::Rc<Home>,
    pub collections: Vec<Category>,
    pub collections_total: u64,
    pub products: HashMap<String, Product>,
    pub balance: Option<i64>,
    /// Skus on the account's wishlist: read when the Shop opens, changed by the hearts.
    pub wishlist: HashSet<String>,
    /// Friend user IDs who have wishlisted a given SKU (module 532423 avatar pile badge).
    pub wishlisted_by: HashMap<String, Vec<dc_state::Id>>,
    /// Module 124557: guard preventing overlapping wishlist writes.
    pub wishlist_busy: bool,
    /// Module 38884: "Added to your Wishlist!" NUX modal (`Some(sku)` when open).
    pub wishlist_nux_sku: Option<String>,
    /// Module 38884: whether the first-add NUX modal has already been shown this session.
    pub wishlist_nux_seen: bool,
    pub filters: Filters,
    pub sort: Sort,
    /// Whether the shopper picked a sort: until then the filters choose it.
    pub sort_chosen: bool,
    pub filters_open: bool,
    pub sort_open: bool,
    /// The search answer of the Browse page: sku ids and whether more pages exist.
    pub results: Option<(Vec<String>, bool)>,
    pub feed: Vec<String>,
    pub modal: Option<String>,
    /// The slide of a bundle the modal previews (`selectedBundleSlide`).
    pub bundle_slide: usize,
    pub shelves: HashMap<String, ScrollHandle>,
    pub notice: Option<String>,
    pub checkout: Option<modal::Checkout>,
    pub(crate) fiat_checkout: Option<checkout::FiatCheckout>,
    /// Animated `STANDARD_BOX` Wumpus Lottie player shared across `Send a gift` modals.
    pub(in crate::ui) gift_box: std::rc::Rc<std::cell::RefCell<super::gift_box_player::Player>>,
    /// The sort of the "Find your style" feed, its select being open, and how many times Shuffle was pressed.
    /// The feed's chosen sort; `None` is the block's default ("For You" when it has recommendations).
    pub feed_sort: Option<Sort>,
    pub feed_menu: bool,
    pub shuffle: u32,
    /// The collection page being shown on the Browse tab (a category's sku id).
    pub collection: Option<String>,
    /// The id of the account's wishlist, learned from the answer to an add.
    pub wishlist_id: Option<String>,
    /// The id of the order an Orbs claim created.
    pub order: Option<String>,
    /// The card the pointer is over (an effect preview plays while it is).
    pub hover_card: Option<String>,
    /// The scroll of the product modal's body.
    pub modal_scroll: ScrollHandle,
    pub catalog_pages: u32,
    pub results_key: String,
    /// When the Shop was last opened, and when each of its pictures was asked for and first drawn (milliseconds
    /// after asking, milliseconds after opening): the loading times the harness reports.
    pub opened_at: Option<std::time::Instant>,
    pub img_asked: HashMap<String, std::time::Instant>,
    pub img_seen: HashMap<String, (u64, u64)>,
    /// How many cards the "Find your style" feed shows (`numVisibleItems` of module 253782: 12, then 12 more each
    /// time the page is scrolled to within 200px of its end, up to 36).
    pub feed_visible: usize,
    /// Width over height of the pictures drawn with a cover fit, by url.
    pub img_aspect: HashMap<String, f32>,
    /// The skus each product batch asked for, by request key: a sku the answer leaves out is absent, and its card is
    /// not drawn (`state: "error"` of module 682301 makes the card return nothing).
    pub sku_batches: HashMap<String, Vec<String>>,
    pub absent: HashSet<String>,
    /// A sideways shelf scroll in progress: from, to, and when it started on the motion clock.
    pub shelf_glide: HashMap<String, (f32, f32, f64, Option<f32>)>,
    /// Module 599062: forced/observed Shop load error message (for error state rendering & retry).
    pub load_error: Option<String>,
    /// Module 783481: Social Layer Storefront coupon purchase complete modal.
    pub coupon_complete: Option<game_shop::CouponCompleteModal>,
    /// Module 787844: in-flight Orbs virtual-currency coupon redeem metadata.
    pub coupon_redeeming: Option<game_shop::PendingCouponRedeem>,
    /// Module 784054: selected product variant index by parent SKU id.
    pub variant_selections: HashMap<String, usize>,
    /// Module 784054: currently hovered product variant swatch `(parent_sku_id, variant_index)`.
    pub variant_hover: Option<(String, usize)>,
    /// Module 814124: active Collectibles Shop Nagbar (`Some(nagbar)` between `<ShopHeader>` and scroller).
    pub nagbar: Option<ShopNagbar>,
    /// Module 849134 (`SocialLayerStorefrontPopover`): Guild Sidebar Game Shop promo popover.
    pub game_shop_popover: Option<game_shop::GameShopPopover>,
    /// Owned collectible SKUs hydrated from `/users/@me/collectibles-purchases`.
    pub owned_skus: HashSet<String>,
    /// Scroll handle for the Browse tab floating filter panel.
    pub filter_scroll: ScrollHandle,
    pub game_servers: game_servers::GameServersState,
    /// `GET /storefront/promotions` for the collectibles storefront (`StorefrontPromotionStore`).
    pub promotions: Vec<deals::Promotion>,
    /// `GET /collectibles-collection-sequenced-offers` (`CollectiblesSequencedOffersStore`), and whether it answered.
    pub sequenced: Option<deals::SequencedOffers>,
    pub sequenced_fetched: bool,
    /// The last daily-deals decision written to the log: the calendar read, an offer returned, the offer
    /// matching the hero, and the experiment gate passing.
    pub daily_deals_logged: Option<(bool, bool, bool, bool)>,
    /// The end of the hero countdown that last ran out: hidden until the promotions change (module 643306).
    pub promotion_ended: Option<i64>,
    /// `CollectiblesSequencedOfferRevealStore`, read from storage on first use.
    pub reveals: Option<deals::Reveals>,
    /// The calendar row already scrolled to its first day.
    pub deals_scrolled: Option<String>,
    pub countdown_ticking: bool,
    /// Where the countdown's digit tiles were laid out, for the main view to draw their digits over them.
    countdown_slots: std::rc::Rc<std::cell::RefCell<deals_view::CountdownSlots>>,
    /// The moving option of the search placeholder, for the main view to draw over the place the header left it.
    placeholder_slot: std::rc::Rc<std::cell::RefCell<PlaceholderSlot>>,
    /// The calendar day the pointer is over.
    pub hover_tile: Option<i64>,
    /// The search words of this visit (`searchSuggestions`), the one in the field (`placeholderIndex`), when it
    /// appeared on the motion clock, and whether it came back from focus (`isResumed`).
    pub suggestions: Vec<&'static str>,
    pub placeholder_index: usize,
    pub placeholder_since: Option<f64>,
    pub placeholder_resumed: bool,
    /// The field's focus at the last frame, the row picked with the arrows, and Escape having closed the list.
    pub search_was_focused: bool,
    pub suggest_selected: Option<usize>,
    pub suggest_dismissed: bool,
    /// The pending wake for the next moving part of the placeholder.
    pub placeholder_wake: Option<f64>,
    /// Whether the editor's own placeholder was last cleared for the cycling one.
    pub search_placeholder_animated: Option<bool>,
    /// `hasUnreadUpdate` of store 673125: a new or unclaimed Orb achievement, shown as the balance pill's dot.
    pub orb_unread: bool,
    /// Whether this opening already logged its first content frame and its first complete frame.
    pub logged_content: bool,
    pub logged_complete: bool,
    /// How many times the page was built since it opened, and the time spent building it.
    pub page_builds: u32,
    pub page_build_us: u64,
    /// Animated `shop_animated_media` tile keys whose bounds intersected `content_mask` on their last paint.
    pub anim_visible: std::rc::Rc<std::cell::RefCell<HashSet<String>>>,
    /// The loading times of this opening (milliseconds after it): each answer, the first content frame and the first
    /// complete frame, as the harness reports them.
    pub timings: Vec<(String, u64)>,
}

impl State {
    pub(super) fn pointer_has_menu(&self, menu: Menu) -> bool {
        self.pointer_in_trigger == Some(menu) || self.pointer_in_menu == Some(menu)
    }

    /// Drops parsed Shop catalog structures while closed so idle memory is returned. Callers must also clear the
    /// matching `shop:*` keys from `Root::fetched` and `Root::requested` so reopening re-fetches cleanly.
    pub(super) fn release_idle_catalog(&mut self, keep_skus: &HashSet<String>) {
        if !self.home.blocks.is_empty() || !self.home.categories.is_empty() {
            self.home = std::rc::Rc::default();
        }
        if !self.orbs.blocks.is_empty() || !self.orbs.categories.is_empty() {
            self.orbs = std::rc::Rc::default();
        }
        self.collections = Vec::new();
        self.collections_total = 0;
        self.catalog_pages = 0;
        self.collection = None;
        self.results = None;
        self.results_key = String::new();
        self.feed = Vec::new();
        self.storefronts = HashMap::new();
        self.game_shops = Vec::new();
        self.storefront_apps = Vec::new();
        self.sku_batches = HashMap::new();
        self.absent = HashSet::new();
        self.img_asked = HashMap::new();
        self.img_seen = HashMap::new();
        self.shelf_glide = HashMap::new();
        self.anim_visible.borrow_mut().clear();
        if keep_skus.is_empty() {
            self.products = HashMap::new();
        } else {
            self.products.retain(|sku, product| {
                keep_skus.contains(sku)
                    || product
                        .variants
                        .iter()
                        .any(|variant| keep_skus.contains(&variant.sku_id))
            });
            if self.products.is_empty() {
                self.products = HashMap::new();
            } else {
                self.products.shrink_to_fit();
            }
        }
    }

    pub(super) fn close_menu(&mut self) {
        self.menu_open = None;
        self.pointer_in_trigger = None;
        self.pointer_in_menu = None;
        self.menu_seq = self.menu_seq.wrapping_add(1);
    }

    pub(super) fn toggle_menu(&mut self, menu: Menu) {
        self.menu_seq = self.menu_seq.wrapping_add(1);
        if self.menu_open == Some(menu) {
            self.menu_open = None;
            self.pointer_in_menu = None;
        } else {
            self.menu_open = Some(menu);
            self.pointer_in_menu = None;
        }
    }

    pub(super) fn pointer_update(
        &mut self,
        menu: Menu,
        from_menu: bool,
        inside: bool,
    ) -> Option<u64> {
        let slot = if from_menu {
            &mut self.pointer_in_menu
        } else {
            &mut self.pointer_in_trigger
        };
        let changed = if inside {
            let prev = *slot;
            *slot = Some(menu);
            prev != Some(menu) || self.menu_open != Some(menu)
        } else if *slot == Some(menu) {
            *slot = None;
            true
        } else {
            false
        };
        if !changed {
            return None;
        }
        self.menu_seq = self.menu_seq.wrapping_add(1);
        Some(self.menu_seq)
    }

    pub(super) fn apply_menu_timer(&mut self, seq: u64, menu: Menu, inside: bool) -> bool {
        if seq != self.menu_seq {
            return false;
        }
        if inside {
            if self.pointer_has_menu(menu) && self.menu_open != Some(menu) {
                self.menu_open = Some(menu);
                return true;
            }
        } else if self.pointer_in_trigger.is_none()
            && self.pointer_in_menu.is_none()
            && self
                .menu_open
                .is_some_and(|open| open == menu || open != Menu::Balance)
        {
            self.menu_open = None;
            return true;
        }
        false
    }
}

/// Visual gradient theme for `CollectiblesShopNagbar` (module 814124).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)]
pub(super) enum ShopNagbarKind {
    Default,
    Nitro,
}

/// Module 814124: Collectibles Shop Nagbar state (`54px`, hidden on Orbs/GameShop/Wishlist).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ShopNagbar {
    pub kind: ShopNagbarKind,
    pub body: String,
    pub terms_label: Option<String>,
    pub terms_url: Option<String>,
    pub cta_label: String,
}

/// Module 814124: whether the Shop nagbar should render for the current Shop sub-surface.
pub(super) fn shop_nagbar_visible(tab: Tab, in_game_shop: bool, wishlist_open: bool) -> bool {
    !matches!(tab, Tab::Orbs | Tab::GameServers) && !in_game_shop && !wishlist_open
}

/// Origin of the Shop load error view (module 599062 `A`: `SHOP_PAGE = 0`, `GIFT_MODAL = 1`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)]
pub(super) enum ShopErrorOrigin {
    ShopPage,
    GiftModal,
}

impl Root {
    /// The Shop is the Home content while its flag is set and nothing else has taken the content area.
    pub(super) fn shop_active(&self) -> bool {
        self.shop.open
            && self.guild.is_none()
            && self.channel.is_none()
            && !self.nitro_open
            && !self.discover.open
            && !self.quests_active()
    }

    pub(in crate::ui) fn open_shop(&mut self, cx: &mut Context<Self>) {
        if self.shop_active() {
            return;
        }
        let from = self.route();
        self.history.visit(
            from,
            super::history::Route {
                guild: None,
                channel: None,
                favorites: false,
                nitro: false,
                guild_guide: false,
                channel_browser: false,
                discover: None,
                quests: false,
                shop: true,
                message_requests: false,
                library: false,
            },
        );
        self.set_shop_open(cx);
    }

    /// The part of `open_shop` a history replay also runs.
    pub(super) fn set_shop_open(&mut self, cx: &mut Context<Self>) {
        self.favorites_view = false;
        self.shop.open = true;
        self.guild = None;
        self.channel = None;
        self.nitro_open = false;
        self.guild_guide_open = false;
        self.channel_browser_open = false;
        self.discover.open = false;
        self.quests.open = false;
        self.clear_navigation_overlays();
        self.trim_offscreen_on_route_change(cx);
        self.shop_enter(cx);
    }

    pub(super) fn shop_enter(&mut self, cx: &mut Context<Self>) {
        self.shop.anim_visible.borrow_mut().clear();
        self.shop_entry_marketing_dismiss();
        self.shop_search_editor(cx);
        self.shop.scroll.set_offset(point(px(0.), px(0.)));
        self.shop.opened_at = Some(std::time::Instant::now());
        self.shop.logged_content = false;
        self.shop.logged_complete = false;
        self.shop.page_builds = 0;
        self.shop.page_build_us = 0;
        self.shop.timings.clear();
        self.shop.feed_visible = FEED_FIRST;
        // Captures draw the same words every run.
        #[cfg(feature = "capture")]
        let mut rng = <rand::rngs::StdRng as rand::SeedableRng>::seed_from_u64(0);
        #[cfg(not(feature = "capture"))]
        let mut rng = rand::rng();
        self.shop.suggestions = search_hint::sample(&mut rng);
        self.shop.placeholder_index = 0;
        self.shop.placeholder_since = None;
        self.shop.placeholder_resumed = false;
        self.shop.suggest_selected = None;
        tracing::debug!(
            cached = self.fetched.contains_key("shop:home"),
            "shop opened"
        );
        self.shop_request("shop:home", data::shop_home_route("home"));
        self.shop_request("shop:orbs", data::shop_home_route("orbs"));
        self.shop_request("shop:balance", data::BALANCE_ROUTE.to_owned());
        // Module 923138 reads the achievements' unread state only for the `2026-07-orbchievements` treatment.
        if self.stores.experiments.variant(ORBCHIEVEMENTS_EXPERIMENT) == Some(1) {
            self.shop_request("shop:orb-unread", ORB_UNREAD_ROUTE.to_owned());
        }
        self.shop_request("shop:promotions", deals::promotions_route());
        self.shop_request("shop:sequenced", deals::SEQUENCED_OFFERS_ROUTE.to_owned());
        self.shop_request("shop:storefronts", data::STOREFRONT_CONFIG_ROUTE.to_owned());
        self.shop_request(
            "shop:purchases",
            crate::ui::profile_editor::PURCHASES_ROUTE.to_owned(),
        );
        if let Some(user) = self.stores.current_user.as_ref().map(|user| user.id) {
            self.shop_request("shop:profile", data::own_profile_route(user));
        }
        if self.shop.tab == Tab::Browse {
            self.shop_browse_enter();
        }
        if let Some(app) = self.shop.game_shop.as_ref().map(|view| view.app.clone()) {
            self.shop_request(
                &game_shop::storefront_key(&app),
                game_shop::storefront_route(&app),
            );
        }
        cx.notify();
    }

    pub(in crate::ui) fn shop_refresh_purchases(&mut self) {
        self.shop_forget("shop:purchases");
        self.shop_request(
            "shop:purchases",
            crate::ui::profile_editor::PURCHASES_ROUTE.to_owned(),
        );
    }

    pub(super) fn shop_request(&mut self, key: &str, route: String) {
        if self.requested.insert(key.to_owned()) {
            let _ = self.requests.send(crate::net::Request::Fetch {
                key: key.to_owned(),
                route,
            });
        }
    }

    pub(super) fn shop_set_tab(&mut self, tab: Tab, cx: &mut Context<Self>) {
        self.shop.tab = tab;
        self.shop.anim_visible.borrow_mut().clear();
        self.shop.game_shop = None;
        self.shop.wishlist_open = false;
        self.shop.close_menu();
        self.shop.modal = None;
        self.shop.scroll.set_offset(point(px(0.), px(0.)));
        match tab {
            Tab::Featured => self.shop_request("shop:home", data::shop_home_route("home")),
            Tab::Orbs => self.shop_request("shop:orbs", data::shop_home_route("orbs")),
            Tab::Browse => self.shop_browse_enter(),
            Tab::GameServers => self.shop_game_servers_enter(),
        }
        cx.notify();
    }

    /// The bytes behind a shop image, asking for them on the first draw.
    pub(super) fn shop_img(&mut self, url: &str) -> Option<std::sync::Arc<gpui::Image>> {
        let key = format!("shop:img:{url}");
        // Through `request_image`, so a download that failed is asked for again (`image_retry`). Sent straight to the
        // network before, a failed or timed-out picture stayed blank for the rest of the session.
        if !self.requested.contains(&key) {
            self.shop
                .img_asked
                .insert(key.clone(), std::time::Instant::now());
        }
        self.request_image(key.clone(), url.to_owned());
        let image = self.images.get(&key).cloned();
        if image.is_some() && !self.shop.img_seen.contains_key(&key) {
            let after = self
                .shop
                .img_asked
                .get(&key)
                .map_or(0, |asked| asked.elapsed().as_millis() as u64);
            let since_open = self
                .shop
                .opened_at
                .map_or(0, |at| at.elapsed().as_millis() as u64);
            tracing::debug!(after, since_open, "shop picture drawn");
            self.shop.img_seen.insert(key, (after, since_open));
        }
        image
    }

    /// Returns an already-cached shop image without triggering a network download.
    pub(super) fn shop_img_ready(&self, url: &str) -> Option<std::sync::Arc<gpui::Image>> {
        let key = format!("shop:img:{url}");
        self.images.get(&key).cloned()
    }

    /// Milliseconds since the Shop was last opened, for the loading-time logs.
    pub(super) fn shop_since_open(&self) -> u64 {
        self.shop
            .opened_at
            .map_or(0, |at| at.elapsed().as_millis() as u64)
    }

    /// Logs, once per opening, the first frame with the page's content and the first with every picture drawn.
    pub(super) fn shop_log_progress(&mut self, content: bool) {
        if content && !self.shop.logged_content {
            self.shop.logged_content = true;
            let at = self.shop_since_open();
            self.shop
                .timings
                .push(("first content frame".to_owned(), at));
            tracing::debug!(
                since_open = self.shop_since_open(),
                builds = self.shop.page_builds,
                build_ms = self.shop.page_build_us / 1000,
                "shop first content frame"
            );
        }
        let asked = self.shop.img_asked.len();
        if content && !self.shop.logged_complete && asked > 0 && self.shop.img_seen.len() >= asked {
            self.shop.logged_complete = true;
            let at = self.shop_since_open();
            self.shop.timings.push(("complete frame".to_owned(), at));
            tracing::debug!(
                since_open = self.shop_since_open(),
                pictures = asked,
                builds = self.shop.page_builds,
                build_ms = self.shop.page_build_us / 1000,
                "shop complete frame"
            );
        }
    }

    /// The pictures the Shop asked for, drawn and still missing, with the times from asking to the first draw.
    #[cfg(feature = "capture")]
    pub(super) fn shop_image_report(&self) -> String {
        let asked = self.shop.img_asked.len();
        let mut waits: Vec<u64> = self
            .shop
            .img_seen
            .values()
            .map(|(after, _)| *after)
            .collect();
        waits.sort_unstable();
        let last = self
            .shop
            .img_seen
            .values()
            .map(|(_, since_open)| *since_open)
            .max()
            .unwrap_or(0);
        let missing: Vec<&String> = self
            .shop
            .img_asked
            .keys()
            .filter(|key| !self.shop.img_seen.contains_key(*key))
            .collect();
        let median = waits.get(waits.len() / 2).copied().unwrap_or(0);
        let max = waits.last().copied().unwrap_or(0);
        let opened = self
            .shop
            .opened_at
            .map_or(0, |at| at.elapsed().as_millis() as u64);
        let mut out = format!(
            "shop pictures: asked {asked}, drawn {}, missing {}, ask-to-draw median {median} ms max {max} ms, last drawn {last} ms after opening, open for {opened} ms",
            waits.len(),
            missing.len()
        );
        for key in missing.iter().take(12) {
            out.push_str(&format!(
                "\n  missing {}",
                key.trim_start_matches("shop:img:")
            ));
        }
        // Every drawn picture with its wait, in the order they arrived.
        let mut drawn: Vec<(&String, &(u64, u64))> = self.shop.img_seen.iter().collect();
        drawn.sort_by_key(|(_, (_, since_open))| *since_open);
        for (key, (after, since_open)) in drawn {
            let url = key.trim_start_matches("shop:img:");
            let tail = url.rsplit('/').take(2).collect::<Vec<_>>().join("<");
            let bytes = self.images.get(key).map_or(0, |image| image.bytes().len());
            out.push_str(&format!(
                "\n  drawn {after} ms after asking, {since_open} ms after opening, {bytes} bytes: {tail}"
            ));
        }
        out
    }

    /// `shop_img` for a picture drawn in a box of `width` x `height` logical pixels: it is decoded at that size times the
    /// window's scale factor (with a quarter more) and no larger, which the cover fit of every caller needs.
    pub(super) fn shop_img_box(
        &mut self,
        url: &str,
        width: f32,
        height: f32,
    ) -> Option<std::sync::Arc<gpui::Image>> {
        let key = format!("shop:img:{url}");
        if !self.requested.contains(&key)
            && let Ok(mut boxes) = crate::net::SHOP_FIT.lock()
        {
            boxes
                .get_or_insert_with(Default::default)
                .insert(key, (width, height));
        }
        self.shop_img(url)
    }

    /// Asks for the products that no answer has delivered yet (`requestProducts` of module 295586: batches of 100).
    pub(super) fn shop_need_products(&mut self, skus: &[String]) {
        // Skus a batch already asked for (answered or still out) are not asked for again.
        let asked: HashSet<&String> = self.shop.sku_batches.values().flatten().collect();
        let mut seen = HashSet::new();
        let missing: Vec<String> = skus
            .iter()
            .filter(|sku| {
                !self.shop.products.contains_key(*sku)
                    && !self.shop.absent.contains(*sku)
                    && !asked.contains(sku)
                    && seen.insert(*sku)
            })
            .cloned()
            .collect();
        for chunk in missing.chunks(100) {
            let key = format!("shop:skus:{}:{}", chunk[0], chunk.len());
            self.shop.sku_batches.insert(key.clone(), chunk.to_vec());
            self.shop_request(&key, data::products_route(chunk));
        }
    }

    pub(super) fn shop_fetched(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(body) = self.fetched.get(key).cloned() else {
            return;
        };
        if key == marketing::MARKETING_KEY {
            // A failed read keeps what the last one gave (`COLLECTIBLES_MARKETING_FETCH_FAILURE` changes nothing).
            if body["fetch_failed"] != true {
                self.shop.entry_marketing = marketing::EntryMarketing::from_answer(&body);
            }
            // The badge is drawn in the DM list, a cached region of its own.
            super::regions::wake_kinds(cx, &[super::regions::Kind::Sidebar]);
            cx.notify();
            return;
        }
        let since_open = self.shop_since_open();
        tracing::debug!(request = shop_request_kind(key), since_open, "shop answer");
        self.shop
            .timings
            .push((shop_request_kind(key).to_owned(), since_open));
        if key.starts_with("shop:usenow:") {
            self.shop_use_now_answered(key, &body, cx);
            return;
        }
        if key.starts_with("shop:order:") {
            self.shop_order_fetched(key, &body, cx);
            return;
        }
        if key.starts_with("shop:checkout:") {
            self.shop_checkout_fetched(key, &body, cx);
            return;
        }
        if key == "shop:claim" {
            if body["ok"] == true && body["fetch_failed"] != true {
                self.show_success_toast(dc_intl::t("6cfuDj").to_owned(), cx);
                self.shop_refresh_purchases();
            } else {
                let msg = body["body"]["message"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .unwrap_or("Failed to claim item.")
                    .to_owned();
                self.put_app_toast(msg, false, cx);
            }
            cx.notify();
            return;
        }
        if self.shop_game_servers_fetched(key, &body, cx) {
            cx.notify();
            return;
        }
        if key == "shop:orb-unread" {
            self.shop.orb_unread = orb_unread(&body);
            cx.notify();
            return;
        }
        if key == "shop:sequenced" {
            // A failed read leaves the calendar out (`COLLECTIBLES_SEQUENCED_OFFERS_FETCH_FAILURE`).
            self.shop.sequenced_fetched = true;
            self.shop.sequenced = if body["fetch_failed"] == true {
                None
            } else {
                deals::parse_sequenced_offers(&body)
            };
            cx.notify();
            return;
        }
        if key == "shop:promotions" {
            if body["fetch_failed"] != true {
                let promotions = deals::parse_promotions(&body);
                // A new answer shows a promotion again once its end changed (module 643306).
                if self.shop.promotion_ended.is_some()
                    && promotions.first().and_then(|p| p.ends_at) != self.shop.promotion_ended
                {
                    self.shop.promotion_ended = None;
                }
                self.shop.promotions = promotions;
            }
            cx.notify();
            return;
        }
        if body["fetch_failed"] == true {
            // A failed batch may be asked for again.
            self.shop.sku_batches.remove(key);
            self.shop_forget(key);
            cx.notify();
            return;
        }
        if key.starts_with("shop:gameshop:") {
            self.shop_gameshop_fetched(key, &body);
            cx.notify();
            return;
        }
        let remember = |this: &mut Root, products: &[Product]| {
            for product in products {
                this.shop
                    .products
                    .insert(product.sku_id.clone(), product.clone());
            }
        };
        match key {
            "shop:wishlist" => {
                // `{body: {id, wishlist_items: [{sku: {id}}]}}` (module 808247's answer to an add or a remove).
                self.shop_take_wishlist(&body["body"]);
            }
            "shop:home" | "shop:orbs" => {
                self.shop_seed_effects(&body);
                let home = data::parse_home(&body);
                for category in &home.categories {
                    remember(self, &category.products);
                }
                let mut wanted = Vec::new();
                for block in &home.blocks {
                    match block {
                        data::Block::Feed {
                            popular,
                            recommended,
                        } if key == "shop:home" => {
                            wanted.extend(popular.iter().take(24).cloned());
                            wanted.extend(recommended.iter().take(24).cloned());
                        }
                        data::Block::Feed { popular, .. } => {
                            wanted.extend(popular.iter().take(12).cloned());
                        }
                        data::Block::Shelf { skus, .. } => {
                            wanted.extend(skus.iter().cloned());
                        }
                        data::Block::Hero(hero) => {
                            wanted.extend(hero.skus.iter().cloned());
                        }
                        _ => {}
                    }
                }
                if key == "shop:home" {
                    self.shop.home = std::rc::Rc::new(home);
                } else {
                    self.shop.orbs = std::rc::Rc::new(home);
                }
                self.shop_need_products(&wanted);
            }
            "shop:balance" => {
                if let Some(bal) = body["balance"].as_u64() {
                    self.sync_orbs_balance(bal);
                } else {
                    self.shop.balance = body["balance"].as_i64();
                }
            }
            "shop:storefronts" => {
                self.shop.storefront_apps = data::storefront_nav_apps(&body);
                if !self.shop.storefront_apps.is_empty() {
                    let route = data::applications_route(&self.shop.storefront_apps);
                    self.shop_request("shop:apps", route);
                }
            }
            "shop:purchases" => {
                self.shop.owned_skus.clear();
                if let Some(list) = body.as_array() {
                    for value in list {
                        if let Some(product) = data::parse_product(value) {
                            if product.kind != data::KIND_VARIANTS_GROUP
                                && !product.sku_id.is_empty()
                            {
                                self.shop.owned_skus.insert(product.sku_id.clone());
                            }
                            for variant in &product.variants {
                                if variant.purchased && !variant.sku_id.is_empty() {
                                    self.shop.owned_skus.insert(variant.sku_id.clone());
                                }
                            }
                            if product.kind == data::KIND_BUNDLE {
                                for item in &product.items {
                                    if !item.sku_id.is_empty() {
                                        self.shop.owned_skus.insert(item.sku_id.clone());
                                    }
                                }
                            }
                        }
                    }
                }
            }
            "shop:apps" => {
                self.shop.game_shops =
                    data::parse_game_shops(&self.shop.storefront_apps.clone(), &body);
            }
            "shop:profile" => {
                if let Some(me) = self.stores.current_user.as_ref() {
                    let uid = me.id;
                    self.fetched.insert(format!("profile:{uid}"), body.clone());
                    if let Some((banner_key, banner_url)) =
                        crate::ui::profile_art::banner_source(uid, None, &body)
                    {
                        self.want_image(banner_key, banner_url, cx);
                    }
                }
                // The wishlist ids are the keys of `wishlist_settings`; the first one is read (`getFirstWishlistId`).
                if let Some(id) = data::wishlist_ids(&body).into_iter().next() {
                    self.shop.wishlist_id = Some(id.clone());
                    self.shop_request("shop:wishlistread", data::wishlist_route(&id));
                }
            }
            "shop:wishlistread" => {
                self.shop_take_wishlist(&body);
            }
            _ if key.starts_with("shop:collections:") => {
                self.shop_seed_effects(&body);
                let (categories, total) = data::parse_collections(&body);
                for category in &categories {
                    remember(self, &category.products);
                }
                self.shop.collections.extend(categories);
                self.shop.collections_total = total;
            }
            _ if key.starts_with("shop:search:") => {
                let (skus, more) = data::parse_search(&body);
                self.shop_need_products(&skus);
                if key == self.shop.results_key {
                    self.shop.results = Some((skus, more));
                }
            }
            _ if key.starts_with("shop:skus:") => {
                let products = data::parse_products(&body);
                remember(self, &products);
                self.shop_seed_effects(&body);
                let touched_wishlist = products.iter().any(|product| {
                    self.shop.wishlist.contains(&product.sku_id)
                        || self.fetched.iter().any(|(k, v)| {
                            k.starts_with("profile-wishlist:")
                                && super::dm_profile::wishlist_entries(v)
                                    .iter()
                                    .any(|(sku, _)| sku == &product.sku_id)
                        })
                });
                if touched_wishlist {
                    self.persist_wishlist_cache();
                }
                if let Some(asked) = self.shop.sku_batches.get(key) {
                    let absent = data::absent_skus(asked, &products);
                    self.shop.absent.extend(absent);
                }
                tracing::debug!(
                    products = products.len(),
                    since_open = self
                        .shop
                        .opened_at
                        .map_or(0, |at| at.elapsed().as_millis() as u64),
                    "shop products answered"
                );
            }
            _ if key.starts_with("shop:feed:") => {
                let (skus, _) = data::parse_search(&body);
                self.shop_need_products(&skus);
                self.shop.feed = skus;
            }
            _ if key.starts_with("shop:product:") => {
                self.shop_seed_effects(&body);
                if let Some(product) = data::parse_product(&body) {
                    remember(self, &[product]);
                }
            }
            _ => {}
        }
        cx.notify();
    }

    /// Seeds `ProfileEffectStore` from any shop, storefront, or wishlist payload with embedded effect layers.
    pub(in crate::ui) fn shop_seed_effects(&mut self, body: &serde_json::Value) {
        let effects = data::parse_profile_effects(body);
        if effects.is_empty() {
            return;
        }
        let mut cache = self.profile_effects.borrow_mut();
        for (sku, effect) in effects {
            cache.store.insert_for(sku, effect);
        }
    }

    /// The wishlist an answer carries: its id, its skus, and the products behind them.
    pub(super) fn shop_take_wishlist(&mut self, list: &serde_json::Value) {
        if let Some(id) = list["id"].as_str() {
            self.shop.wishlist_id = Some(id.to_owned());
        }
        self.shop_seed_effects(list);
        for product in data::parse_wishlist_products(list) {
            self.shop.products.insert(product.sku_id.clone(), product);
        }
        if let Some(items) = list["wishlist_items"].as_array() {
            let skus: Vec<String> = items
                .iter()
                .filter_map(|item| {
                    item["sku"]["id"]
                        .as_str()
                        .or_else(|| item["sku_id"].as_str())
                        .map(str::to_owned)
                })
                .collect();
            self.shop.wishlist = skus.iter().cloned().collect();
            self.shop.wishlist_order = skus.clone();
            self.shop_need_products(&skus);
            self.editor_wishlist_need(&skus);
            if let Some(me) = self.stores.current_user.as_ref().map(|user| user.id) {
                self.fetched
                    .insert(format!("profile-wishlist:{me}"), list.clone());
                if let Some(wid) = list["id"].as_str() {
                    self.wishlist_ids_cache.insert(me, wid.to_owned());
                }
            }
            self.persist_wishlist_cache();
        }
    }

    pub(super) fn shop_is_wishlisted(&self, sku: &str) -> bool {
        self.shop.wishlist.contains(sku)
    }

    pub(super) fn shop_wishlist_toggle(&mut self, sku: &str, cx: &mut Context<Self>) {
        self.shop_toggle_wishlist(sku, cx);
    }

    pub(super) fn shop_open_gift(
        &mut self,
        sku: &str,
        recipient_id: Option<dc_state::Id>,
        cx: &mut Context<Self>,
    ) {
        self.shop_buy_for(sku, true, recipient_id, false, cx);
    }

    pub(super) fn shop_open_wishlist_gift(
        &mut self,
        sku: &str,
        recipient_id: dc_state::Id,
        cx: &mut Context<Self>,
    ) {
        self.shop_buy_for(sku, true, Some(recipient_id), true, cx);
    }

    /// Asks for a read again after an error.
    fn shop_forget(&mut self, key: &str) {
        self.requested.remove(key);
        self.fetched.remove(key);
    }

    /// Writes the raw answers the page parses to `design/parity/shop-dump-<name>.json` (a harness step); the shapes are
    /// noted beside each parser in `data`.
    #[cfg(feature = "capture")]
    pub fn shop_dump(&self) -> String {
        let mut written = Vec::new();
        for (key, body) in &self.fetched {
            if let Some(name) = key.strip_prefix("shop:") {
                let name = name.replace(':', "-");
                let path = format!("design/parity/shop-dump-{name}.json");
                let text = serde_json::to_string_pretty(body).unwrap_or_default();
                if std::fs::write(&path, text).is_ok() {
                    written.push(name);
                }
            }
        }
        written.sort();
        let timings: Vec<String> = self
            .shop
            .timings
            .iter()
            .map(|(what, at)| format!("  {at:>6} ms {what}"))
            .collect();
        format!(
            "shop dump: {}\n{}\nshop timings (page built {} times, {} ms):\n{}",
            written.join(", "),
            self.shop_image_report(),
            self.shop.page_builds,
            self.shop.page_build_us / 1000,
            timings.join("\n")
        )
    }

    /// A harness step: opens the product modal and the Orbs checkout for a sku in memory, in a chosen state. Nothing is
    /// sent: `review` is the review step; `done` and `done-consumed` the collected modal; `owned`, `funds`, `bundle`,
    /// `expired`, `late` and `generic` the review with the notice a failed claim shows.
    #[cfg(feature = "capture")]
    pub fn script_shop_checkout(&mut self, words: &[&str], cx: &mut Context<Self>) -> String {
        let Some(sku) = words.first() else {
            return "shop checkout: no sku".to_owned();
        };
        let state = words.get(1).copied().unwrap_or("review");
        self.shop_open_product(sku, cx);
        if state == "open" {
            return format!("shop checkout: {sku} open");
        }
        let error = match state {
            "owned" => Some("Item already owned."),
            "funds" => Some("Not enough Orbs."),
            "bundle" => Some("You already own one or more items in this bundle."),
            "expired" => Some("Your checkout session expired. Reopen checkout to continue."),
            "late" => Some(data::ENTITLEMENTS_LATE),
            "generic" => Some(data::GENERIC_CLAIM_ERROR),
            _ => None,
        };
        let stage = if state.starts_with("done") {
            modal::ClaimStage::Done
        } else {
            modal::ClaimStage::Review
        };
        self.shop.checkout = Some(modal::Checkout {
            sku: (*sku).to_owned(),
            gift: false,
            orbs: true,
            stage,
            error,
            reads: 0,
            consumed: state == "done-consumed",
        });
        cx.notify();
        format!("shop checkout: {sku} {state}")
    }

    #[cfg(feature = "capture")]
    pub(crate) fn script_shop_error(&mut self, arg: &str, cx: &mut Context<Self>) -> String {
        if arg.trim() == "clear" {
            self.shop.load_error = None;
            cx.notify();
            return "shop-error: cleared".to_owned();
        }
        self.set_shop_open(cx);
        self.shop.load_error = Some(if arg.trim().is_empty() {
            "HTTP 503 Service Unavailable (collectibles-categories)".to_owned()
        } else {
            arg.trim().to_owned()
        });
        cx.notify();
        "shop-error: opened".to_owned()
    }

    /// Capture only: `shop-countdown <seconds>`: a live sale of 20% on the hero's collection that ends in `seconds`,
    /// in place of the promotions read from the API.
    #[cfg(feature = "capture")]
    pub(crate) fn script_shop_countdown(&mut self, arg: &str, cx: &mut Context<Self>) -> String {
        let Some(seconds) = arg.trim().parse::<i64>().ok() else {
            return "shop-countdown: seconds?".to_owned();
        };
        let Some(collection) = self.shop.home.blocks.iter().find_map(|block| match block {
            data::Block::Hero(hero) => Some(hero.category.clone()),
            _ => None,
        }) else {
            return "shop-countdown: no hero".to_owned();
        };
        let now = deals_view::now_ms();
        self.shop.promotions = vec![deals::Promotion {
            id: "0".to_owned(),
            application_id: data::APPLICATION_ID.to_owned(),
            sku_ids: None,
            starts_at: Some(now - 1_000),
            ends_at: Some(now + seconds * 1_000),
            reward_status: None,
            discount: Some((2, 20, true)),
            collectibles: Some(deals::Collectibles::Sale {
                collection_id: collection,
                style: deals::CountdownStyle::Dark,
                show_cta: false,
                left: false,
            }),
            nav_tab: None,
            targeted_offer: false,
        }];
        self.shop.promotion_ended = None;
        cx.notify();
        "shop-countdown: on".to_owned()
    }

    #[cfg(feature = "capture")]
    pub(super) fn shop_search_editors(&self) -> Vec<Entity<Editor>> {
        if self.shop_active() {
            self.shop.search.iter().cloned().collect()
        } else {
            Vec::new()
        }
    }

    // ---- the search field ----

    fn shop_search_editor(&mut self, cx: &mut Context<Self>) {
        if self.shop.search.is_some() {
            return;
        }
        let editor = cx.new(|cx| {
            let mut style = editor_style();
            style.size = 14.;
            style.line_height = 18.;
            style.text = "--input-text-default".into();
            style.caret = "--input-text-default".into();
            style.placeholder = "--input-placeholder-text-default".into();
            let mut editor = Editor::new(style, cx);
            editor.set_placeholder(dc_intl::tr("Search the Shop").into());
            editor.set_reports_all_edits(true);
            editor
        });
        let events = cx.subscribe(&editor, |this, editor, event: &EditorEvent, cx| {
            match event {
                // `es`: typing reopens the list and drops the arrow selection.
                EditorEvent::Edited => {
                    this.shop.suggest_dismissed = false;
                    this.shop.suggest_selected = None;
                }
                EditorEvent::Cancel => {
                    editor.update(cx, |editor, _| editor.set_text(""));
                    this.shop_search("", cx);
                }
                // Enter sends the text to the catalog (`ee` of module 685491).
                EditorEvent::Submit(text) => this.shop_search(text.trim(), cx),
            }
            cx.notify();
        });
        self.shop.search = Some(editor);
        self.shop.events = Some(events);
    }

    /// Lets the filters pick the sort while the shopper has not (`userHasSelectedSort`).
    pub(super) fn shop_default_sort(&mut self) {
        if !self.shop.sort_chosen {
            self.shop.sort = self.shop.filters.default_sort();
        }
    }

    /// Runs a search on the Browse page, or clears it.
    pub(super) fn shop_search(&mut self, text: &str, cx: &mut Context<Self>) {
        self.shop.filters.search = text.chars().take(256).collect();
        self.shop_default_sort();
        if self.shop.tab != Tab::Browse {
            self.shop_set_tab(Tab::Browse, cx);
        } else {
            self.shop_browse_enter();
        }
        cx.notify();
    }

    // ---- the page ----

    /// Module 599062 (`h`): Shop Load Error View (`i5SQ74` "Well, this is awkward.", `LuhKs2` / `+2QBZX`,
    /// staff-only debug message when `flags & 1 != 0`, and primary `+hivLW` "Reload" button).
    pub(super) fn shop_load_error_view(
        &self,
        origin: ShopErrorOrigin,
        error_message: Option<&str>,
        retry_key: &'static str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let light = super::theme() == dc_tokens::Theme::Light;
        let art_url = if light {
            "https://discord.com/assets/9afc0a2d5f56c719.svg"
        } else {
            "https://discord.com/assets/fe8bf3ee09628502.svg"
        };
        let art = self.images.get(art_url).cloned();
        let desc = match origin {
            ShopErrorOrigin::GiftModal => dc_intl::t("+2QBZX"),
            ShopErrorOrigin::ShopPage => dc_intl::t("LuhKs2"),
        };
        let is_staff = self
            .stores
            .current_user
            .as_ref()
            .is_some_and(|u| u.flags & 1 != 0);
        let debug_line = (is_staff || cfg!(feature = "capture"))
            .then_some(error_message)
            .flatten()
            .filter(|m| !m.is_empty())
            .map(|m| format!("staff-only debug: {m}"));
        let mut container = div()
            .id("shop-load-error")
            .w_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center();
        container = match origin {
            ShopErrorOrigin::ShopPage => container.mt(px(80.)).min_h(px(300.)),
            ShopErrorOrigin::GiftModal => container.p(px(24.)),
        };
        container
            .child(match art {
                Some(image) => img(image)
                    .h(px(140.))
                    .object_fit(gpui::ObjectFit::Contain)
                    .into_any_element(),
                None => icon("storefront_store", 56., "--icon-muted").into_any_element(),
            })
            .child(
                div()
                    .mt(px(24.))
                    .mb(px(12.))
                    .text_size(px(24.))
                    .line_height(px(30.))
                    .font_weight(gpui::FontWeight(600.))
                    .text_color(color("--text-strong"))
                    .child(dc_intl::t("i5SQ74")),
            )
            .child(
                div()
                    .max_w(px(420.))
                    .text_center()
                    .text_size(px(16.))
                    .line_height(px(20.))
                    .text_color(color("--text-default"))
                    .child(desc),
            )
            .when_some(debug_line, |col, line| {
                col.child(
                    div()
                        .mt(px(8.))
                        .text_size(px(12.))
                        .text_color(color("--text-muted"))
                        .child(line),
                )
            })
            .child(
                div()
                    .id("shop-load-error-reload")
                    .mt(px(24.))
                    .h(px(38.))
                    .px(px(20.))
                    .rounded(px(8.))
                    .bg(color("--control-primary-background-default"))
                    .hover(|s| s.bg(color("--control-primary-background-hover")))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(14.))
                    .font_weight(gpui::FontWeight(600.))
                    .text_color(color("--white"))
                    .child(dc_intl::t("+hivLW"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.shop.load_error = None;
                        this.shop_forget(retry_key);
                        this.fetch_failures.remove(retry_key);
                        this.open_shop(cx);
                    })),
            )
            .into_any_element()
    }

    /// The page: the header and the bar under it, drawn by the main view, over the scroller, a region of its own
    /// (`regions::Kind::Shop`), so the header's moving placeholder does not build the page's cards again each frame.
    pub(super) fn shop_page(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let in_game_shop = self.shop.game_shop.is_some() && !self.shop.wishlist_open;
        let header = self.regions.place(
            super::regions::Kind::ShopHeader,
            super::regions::style_of(super::regions::Kind::ShopHeader),
        );
        let view = self.regions.place(
            super::regions::Kind::Shop,
            super::regions::style_of(super::regions::Kind::Shop),
        );
        let notice = self.shop.notice.clone().map(|message| {
            div()
                .absolute()
                .bottom(px(16.))
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .child(
                    text(14., 18., 500., "--text-strong")
                        .px(px(16.))
                        .py(px(10.))
                        .rounded(px(8.))
                        .bg(color("--background-surface-higher"))
                        .child(message),
                )
        });
        let nagbar = shop_nagbar_visible(self.shop.tab, in_game_shop, self.shop.wishlist_open)
            .then(|| self.shop_nagbar_bar(cx))
            .flatten();
        div()
            .flex_1()
            .min_w(px(0.))
            .h_full()
            .relative()
            .pt(px(1.))
            // `.shop_Mqg79R`: the 1px top border over the page's own `--background-base-lower`.
            .bg(color("--background-base-lower"))
            .child(super::settings::client_theme::frame_border_overlay(
                super::settings::client_theme::BorderOver::Painted,
            ))
            .child(
                div()
                    .parity("shop-page")
                    .relative()
                    .size_full()
                    .flex()
                    .flex_col()
                    .bg(color("--background-base-lower"))
                    .child(header)
                    .child(self.shop_placeholder_option())
                    .children(nagbar)
                    .child(
                        div()
                            .parity("shop-view")
                            .relative()
                            .flex_1()
                            .min_h(px(0.))
                            .child(view)
                            .child(self.shop_countdown_digits()),
                    )
                    .children(notice),
            )
            .into_any_element()
    }

    /// The page's header bar (the `ShopHeader` region's content): the Shop's tabs and search, or a game shop's bar.
    pub(super) fn shop_header_region(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.shop.placeholder_slot.borrow_mut().live = false;
        if !self.shop_active() {
            return div().into_any_element();
        }
        if self.shop.game_shop.is_some() && !self.shop.wishlist_open {
            self.shop_game_header(cx)
        } else {
            self.shop_header(window, cx)
        }
    }

    /// The scroller of the page and its scrollbar (the `Shop` region's content).
    pub(super) fn shop_body(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let started = std::time::Instant::now();
        let body = self.shop_body_inner(window, cx);
        self.shop.page_builds += 1;
        self.shop.page_build_us += started.elapsed().as_micros() as u64;
        body
    }

    fn shop_body_inner(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        self.shop.countdown_slots.borrow_mut().clear();
        if !self.shop_active() {
            return div().into_any_element();
        }
        let in_game_shop = self.shop.game_shop.is_some() && !self.shop.wishlist_open;
        let scroll = self.shop.scroll.clone();
        let active_key = match self.shop.tab {
            Tab::Featured => "shop:home",
            Tab::Orbs => "shop:orbs",
            Tab::Browse => "shop:collections:0",
            Tab::GameServers => "shop:gameservers:catalog",
        };
        let has_load_error = self.shop.load_error.is_some()
            || (self.fetch_failures.contains_key(active_key)
                && !self.fetched.contains_key(active_key));
        let body = if has_load_error {
            let msg = self.shop.load_error.clone();
            self.shop_load_error_view(ShopErrorOrigin::ShopPage, msg.as_deref(), active_key, cx)
        } else {
            match self.shop.tab {
                _ if self.shop.wishlist_open => self.shop_wishlist_page(window, cx),
                _ if in_game_shop => self.shop_game_body(window, cx),
                Tab::Featured => self.shop_featured(false, window, cx),
                Tab::Orbs => self.shop_featured(true, window, cx),
                Tab::Browse => self.shop_browse(window, cx),
                Tab::GameServers => self.shop_game_servers(window, cx),
            }
        };
        let scroller = div()
            .id("shop-scroll")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&scroll)
            .pr(px(GUTTER))
            .child(body);
        div()
            .relative()
            .size_full()
            .child(scroller)
            .child(gutter_scrollbar(scroll))
            .into_any_element()
    }

    /// Capture only: `shop-nagbar [default|nitro|close]` (module 814124).
    #[cfg(feature = "capture")]
    pub(crate) fn script_shop_nagbar(&mut self, arg: &str, cx: &mut Context<Self>) -> String {
        let mode = arg.trim();
        if mode == "close" {
            self.shop.nagbar = None;
            cx.notify();
            return "shop-nagbar: closed".to_owned();
        }
        self.open_shop(cx);
        let nitro = mode == "nitro";
        self.shop.nagbar = Some(ShopNagbar {
            kind: if nitro {
                ShopNagbarKind::Nitro
            } else {
                ShopNagbarKind::Default
            },
            body: if nitro {
                "Nitro members save up to 25% on Shop Avatar Decorations and Profile Effects."
                    .to_owned()
            } else {
                "Spring Collection is here for a limited time — browse new Profile Effects!"
                    .to_owned()
            },
            terms_label: None,
            terms_url: None,
            cta_label: if nitro {
                "Get Nitro".to_owned()
            } else {
                "Browse Shop".to_owned()
            },
        });
        cx.notify();
        format!("shop-nagbar: {mode}")
    }

    /// Module 814124 (`CollectiblesShopNagbar`): 54px dark-forced promo bar (`Default` `#212259 -> #343d88`
    /// or `Nitro` `#8547c6 -> #b845c1`), Tag/Nitro icon, body + underlined `"Terms apply."` (`WQdkbb`),
    /// `overlay-primary` sm CTA, and `X` dismiss (`WAI6xu`).
    fn shop_nagbar_bar(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let nag = self.shop.nagbar.as_ref()?.clone();
        let bg = match nag.kind {
            ShopNagbarKind::Default => gpui::linear_gradient(
                90.,
                gpui::linear_color_stop(gpui::rgba(0x212259ff), 0.),
                gpui::linear_color_stop(gpui::rgba(0x343d88ff), 1.),
            ),
            ShopNagbarKind::Nitro => gpui::linear_gradient(
                90.,
                gpui::linear_color_stop(gpui::rgba(0x8547c6ff), 0.),
                gpui::linear_color_stop(gpui::rgba(0xb845c1ff), 1.),
            ),
        };
        let lead_icon = match nag.kind {
            ShopNagbarKind::Default => "shop_header",
            ShopNagbarKind::Nitro => "nitro_wheel",
        };
        let terms_text = nag
            .terms_label
            .unwrap_or_else(|| dc_intl::t("WQdkbb").to_owned());
        let terms_url = nag.terms_url.unwrap_or_else(|| {
            "https://support.discord.com/hc/en-us/articles/13410113109911".to_owned()
        });
        let is_nitro = nag.kind == ShopNagbarKind::Nitro;

        Some(
            div()
                .id("shop-nagbar")
                .relative()
                .flex_none()
                .w_full()
                .h(px(54.))
                .px(px(20.))
                .bg(bg)
                .flex()
                .items_center()
                .justify_center()
                .gap(px(12.))
                .child(icon(lead_icon, 20., "--white"))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(
                            div()
                                .text_size(px(14.))
                                .line_height(px(20.))
                                .font_weight(gpui::FontWeight(600.))
                                .text_color(gpui::rgba(0xffffffff))
                                .child(nag.body),
                        )
                        .child(
                            div()
                                .id("shop-nagbar-terms")
                                .text_size(px(13.))
                                .line_height(px(18.))
                                .text_color(gpui::rgba(0xe3e5e8ff))
                                .underline()
                                .cursor_pointer()
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    cx.open_url(&terms_url);
                                }))
                                .child(terms_text),
                        ),
                )
                .child(
                    div()
                        .id("shop-nagbar-cta")
                        .h(px(32.))
                        .px(px(14.))
                        .rounded(px(8.))
                        .bg(gpui::rgba(0xffffffff))
                        .hover(|s| s.bg(gpui::rgba(0xe3e5e8ff)))
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(13.))
                        .font_weight(gpui::FontWeight(600.))
                        .text_color(gpui::rgba(0x111214ff))
                        .child(nag.cta_label)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.shop.nagbar = None;
                            if is_nitro {
                                this.open_purchase(false, cx);
                            } else {
                                this.shop_set_tab(Tab::Browse, cx);
                            }
                        })),
                )
                .child(
                    div()
                        .id("shop-nagbar-close")
                        .aria_label(dc_intl::t("WAI6xu"))
                        .absolute()
                        .right(px(12.))
                        .size(px(32.))
                        .rounded(px(6.))
                        .hover(|s| s.bg(gpui::rgba(0xffffff20)))
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .justify_center()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.shop.nagbar = None;
                            cx.notify();
                        }))
                        .child(icon("mod_close", 16., "--white")),
                )
                .into_any_element(),
        )
    }

    // ---- the header ----

    /// `headerBar_ViLURN`: 49px tall (the 1px rule included), the shop mark, the tabs, and the search, wishlist and Orbs
    /// balance at the right.
    fn shop_header(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let open = self.shop.menu_open;
        let (visible, overflow) = self.shop_nav_split(window);
        let mut nav = div()
            .parity("shop-nav")
            .h(px(48.))
            .ml(px(44.))
            .flex()
            .items_center()
            .gap(px(32.));
        // The promotion's collection page selects the promotion's tab instead of Browse.
        let on_promotion = deals::nav_tab(&self.shop.promotions).is_some_and(|promotion| {
            self.shop.tab == Tab::Browse
                && self.shop.collection.as_deref() == Some(promotion.collection_id.as_str())
        });
        for option in &visible {
            let (label, active) = match &option.promotion {
                Some(promotion) => (SharedString::from(promotion.title.clone()), on_promotion),
                None => (
                    SharedString::from(dc_intl::tr(option.label)),
                    !on_promotion && option.tab.is_some_and(|tab| tab == self.shop.tab),
                ),
            };
            nav = nav.child(self.shop_nav_item(
                option.id,
                label,
                active,
                option.menu,
                option.promotion.as_ref(),
                cx,
            ));
        }
        if !overflow.is_empty() {
            nav = nav.child(self.shop_nav_item(
                "more",
                dc_intl::tr("More").into(),
                false,
                Some(Menu::More),
                None,
                cx,
            ));
        }
        let search = self.shop_search_field(window, cx);
        let wishlist = self.shop_wishlist_button(cx);
        let balance = self.shop_balance_pill(cx);
        let menu = open.and_then(|menu| self.shop_menu(window, menu, cx));
        div()
            .parity("shop-header")
            .relative()
            .flex_none()
            .w_full()
            .h(px(HEADER))
            .pl(px(16.))
            .pr(px(12.))
            .flex()
            .items_center()
            .child(
                // The shop mark is a button that goes to the Featured tab (`onClick: () => s(G2.HOME)` of module 685491).
                div()
                    .id("shop-mark")
                    .size(px(24.))
                    .flex_none()
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| this.shop_set_tab(Tab::Featured, cx)))
                    .child(icon("shop_header", 24., "--text-strong")),
            )
            .child(nav)
            .child(div().flex_1())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(search)
                    .child(wishlist)
                    .child(balance),
            )
            .child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom_0()
                    .h(px(1.))
                    .bg(color("--background-mod-subtle")),
            )
            .children(menu)
            .into_any_element()
    }

    fn shop_nav_item(
        &mut self,
        id: &'static str,
        label: SharedString,
        active: bool,
        menu: Option<Menu>,
        promotion: Option<&deals::NavTab>,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let collection = promotion.map(|promotion| promotion.collection_id.clone());
        let leading = promotion.and_then(|promotion| nav_icon(promotion.icon.as_deref()));
        let open = menu.is_some() && self.shop.menu_open == menu;
        let tab = match id {
            "featured" => Some(Tab::Featured),
            "browse" => Some(Tab::Browse),
            "orbs" => Some(Tab::Orbs),
            "game-servers" => Some(Tab::GameServers),
            _ => None,
        };
        let beta = id == "game-servers";
        let live = tab.is_some() || menu.is_some() || collection.is_some();
        div()
            .id(SharedString::from(format!("shop-nav-{id}")))
            .group(SharedString::from(format!("shop-nav-{id}")))
            .relative()
            .flex_none()
            .h_full()
            .flex()
            .items_center()
            .when(live, |item| item.cursor_pointer())
            .when_some(leading, |item, name| {
                item.child(icon(name, 18., "--text-default"))
                    .child(div().w(px(4.)))
            })
            .child(
                text(16., 20., 500., "--text-default")
                    .flex()
                    .items_center()
                    .child(label),
            )
            .when(beta, |item| item.child(div().w(px(8.))).child(beta_badge()))
            .when(menu.is_some(), |item| {
                item.child(
                    div()
                        .w(px(20.))
                        .flex()
                        .justify_end()
                        .items_center()
                        .child(icon(
                            if open { "shop_caret_up" } else { "shop_caret" },
                            12.,
                            "--text-default",
                        )),
                )
            })
            .child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom_0()
                    .h(px(2.))
                    .when(active, |bar| bar.bg(color("--text-strong")))
                    .when(!active && live, |bar| {
                        bar.group_hover(SharedString::from(format!("shop-nav-{id}")), |bar| {
                            bar.bg(color("--background-brand"))
                        })
                    }),
            )
            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                if let Some(menu) = menu {
                    this.shop_pointer(menu, false, *hovered, cx);
                }
            }))
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some(collection) = &collection {
                    this.shop_open_collection(collection, cx);
                } else if let Some(tab) = tab {
                    this.shop_set_tab(tab, cx);
                } else if let Some(menu) = menu {
                    this.shop.toggle_menu(menu);
                    cx.notify();
                }
            }))
    }

    /// `searchBar`: 256 by 32 (`--custom-search-bar-width`; 182 without the upgraded search) with the 12px magnifier
    /// in a 22px box, the cycling "Shop for {option}" over the empty field, and the "Popular Searches" list under it
    /// while the empty field has focus (`w` of module 513513).
    fn shop_search_field(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(editor) = self.shop.search.clone() else {
            return div().into_any_element();
        };
        let focused = editor.read(cx).focus_handle(cx).is_focused(window);
        let filled = !editor.read(cx).text().is_empty();
        let border = if focused { 2. } else { 1. };
        let upgraded = self.shop_upgraded_search();
        let width = if upgraded {
            search_hint::WIDE
        } else {
            search_hint::DEFAULT
        };
        let animated =
            upgraded && !crate::ui::motion::reduced() && !self.shop.suggestions.is_empty();
        if self.shop.search_placeholder_animated != Some(animated) {
            self.shop.search_placeholder_animated = Some(animated);
            let placeholder = if animated { "" } else { dc_intl::t("arz34K") };
            editor.update(cx, |editor, _| {
                editor.set_placeholder(placeholder.to_owned())
            });
        }
        if focused != self.shop.search_was_focused {
            self.shop.search_was_focused = focused;
            if focused {
                // `ea`: focus resumes the option in place and reopens the list.
                self.shop.placeholder_resumed = true;
                self.shop.suggest_dismissed = false;
                self.shop.suggest_selected = None;
            }
        }
        let placeholder = (animated && !filled).then(|| {
            // Held while the window is in the background, minimised or covered: nothing there sees it move.
            let shown =
                window.is_window_active() && window.visibility() == gpui::WindowVisibility::Visible;
            self.shop_search_placeholder(focused || !shown, border, cx)
        });
        let list_open = animated && focused && !filled && !self.shop.suggest_dismissed;
        let suggestions = list_open.then(|| self.shop_search_suggestions(border, cx));
        div()
            .parity_with_border("shop-search", border)
            .relative()
            .flex_none()
            .w(px(width))
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.shop.suggest_dismissed {
                        this.shop.suggest_dismissed = false;
                        cx.notify();
                    }
                }),
            )
            .when(list_open, |field| {
                field.capture_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                    let count = this.shop.suggestions.len();
                    match event.keystroke.key.as_str() {
                        key @ ("up" | "down") => {
                            this.shop.suggest_selected = search_hint::step_selection(
                                this.shop.suggest_selected,
                                key == "down",
                                count,
                            );
                        }
                        "escape" => {
                            this.shop.suggest_dismissed = true;
                            this.shop.suggest_selected = None;
                        }
                        "enter" => match this.shop.suggest_selected {
                            Some(at) => this.shop_pick_suggestion(at, cx),
                            None => return,
                        },
                        _ => return,
                    }
                    cx.stop_propagation();
                    cx.notify();
                }))
            })
            .h(px(32.))
            .border(px(border))
            .border_color(color(if focused {
                "--input-border-active"
            } else {
                "--input-border-default"
            }))
            .rule(crate::ui::motion::Rule::TextField)
            .rounded(px(8.))
            .bg(color("--input-background-default"))
            .pl(px(4. - border))
            .pr(px(5. - border))
            .flex()
            .items_center()
            .gap(px(4.))
            .child(
                div()
                    .size(px(22.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon("shop_search", 12., "--interactive-text-default")),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .h(px(18.))
                    .child(editor.clone()),
            )
            .when(filled, |row| {
                row.child(
                    div()
                        .id("shop-search-clear")
                        .size(px(22.))
                        .flex_none()
                        .rounded(px(4.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(editor) = this.shop.search.clone() {
                                editor.update(cx, |editor, _| editor.set_text(""));
                            }
                            this.shop_search("", cx);
                        }))
                        .child(icon("discover_clear", 12., "--interactive-text-default")),
                )
            })
            .children(placeholder)
            .children(suggestions)
            .into_any_element()
    }

    /// `H` of module 513513 (`animatedPlaceholder_AV6l5m`): "Shop for {option}" in the placeholder colour, 31px from the
    /// field's left (`--control-item-height-sm` less 1), 12px from its right, centred. The option fades in and out over
    /// its 7 seconds and a shine crosses it at 4s; with focus it stands still.
    fn shop_search_placeholder(
        &mut self,
        focused: bool,
        border: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let frozen = crate::ui::motion::is_frozen();
        let now = crate::ui::motion::now();
        let moving = !(focused || frozen);
        if moving {
            let since = *self.shop.placeholder_since.get_or_insert(now);
            let t = now - since;
            let count = self.shop.suggestions.len().max(1);
            if t >= search_hint::CYCLE_MS {
                let steps = (t / search_hint::CYCLE_MS).floor();
                self.shop.placeholder_index =
                    (self.shop.placeholder_index + steps as usize) % count;
                self.shop.placeholder_since = Some(since + steps * search_hint::CYCLE_MS);
                self.shop.placeholder_resumed = false;
            }
            // The header is built again when the option changes; the fades and the shine in between are drawn by the
            // main view (`shop_placeholder_option`), frame by frame.
            let since = self.shop.placeholder_since.unwrap_or(now);
            self.shop_placeholder_wake(since + search_hint::CYCLE_MS, cx);
        } else {
            self.shop.placeholder_since = None;
        }
        let option = self
            .shop
            .suggestions
            .get(self.shop.placeholder_index)
            .map(|key| dc_intl::t(key))
            .unwrap_or_default();
        let whole = dc_intl::format("bRwRwX", &[("option", dc_intl::Arg::Str("\u{0}".into()))]);
        let (before, after) = whole.split_once('\u{0}').unwrap_or((whole.as_str(), ""));
        let placeholder = color("--input-placeholder-text-default");
        let option_place = if moving {
            // `animatedPlaceholderShine_AV6l5m`: the gradient's highlight and peak over the placeholder colour.
            let colors = if super::theme() == dc_tokens::Theme::Light {
                let brand = color("--control-primary-background-default");
                [placeholder, brand, brand]
            } else {
                [placeholder, color("--text-default"), color("--text-strong")]
            };
            {
                let mut slot = self.shop.placeholder_slot.borrow_mut();
                slot.live = true;
                slot.since = self.shop.placeholder_since.unwrap_or(now);
                slot.resumed = self.shop.placeholder_resumed;
                slot.option = option.to_owned();
                slot.colors = colors;
                slot.bounds = None;
            }
            let slot = self.shop.placeholder_slot.clone();
            // The option's place, its width kept by the text drawn clear: the main view draws the option there.
            div()
                .flex_none()
                .relative()
                .text_color(gpui::transparent_black())
                .child(option.to_owned())
                .child(
                    gpui::canvas(
                        move |bounds, window, _| {
                            slot.borrow_mut().bounds = Some((bounds, window.content_mask()));
                        },
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .inset_0(),
                )
        } else {
            div().flex_none().child(option.to_owned())
        };
        div()
            .absolute()
            .top_0()
            .bottom_0()
            // Insets count from inside the border.
            .left(px(31. - border))
            .right(px(12. - border))
            .flex()
            .items_center()
            .overflow_hidden()
            .whitespace_nowrap()
            .text_size(px(14.))
            .line_height(px(18.))
            .text_color(placeholder)
            .child(before.to_owned())
            .child(option_place)
            .when(!after.is_empty(), |row| row.child(after.to_owned()))
            .into_any_element()
    }

    /// The moving option of the search placeholder (`PlaceholderSlot`), drawn by the main view over the place the
    /// header left for it: its fade (`placeholderOptionFade_AV6l5m`) and its shine, each character in the gradient's
    /// colour at its middle. While it moves it asks for the main view's next frame alone, on the shared frame clock;
    /// between the motions it waits for the next one.
    fn shop_placeholder_option(&self) -> AnyElement {
        let slot = self.shop.placeholder_slot.clone();
        gpui::canvas(
            |_, _, _| {},
            move |_, _, window, cx| {
                let mut slot = slot.borrow_mut();
                let Some((bounds, mask)) = slot.bounds.filter(|_| slot.live) else {
                    return;
                };
                let now = crate::ui::motion::now();
                let t = now - slot.since;
                if t >= search_hint::CYCLE_MS {
                    // The header changes the option at this time.
                    return;
                }
                let opacity = search_hint::option_opacity(t, slot.resumed);
                let shine = search_hint::shine_position(t);
                let chars = slot.option.chars().count().max(1) as f32;
                let mut style = window.text_style();
                style.font_size = px(14.).into();
                style.line_height = px(18.).into();
                let runs: Vec<gpui::TextRun> = slot
                    .option
                    .chars()
                    .enumerate()
                    .map(|(index, ch)| {
                        let tint = match shine {
                            Some(position) => search_hint::shine_color(
                                (index as f32 + 0.5) / chars,
                                position,
                                slot.colors,
                            ),
                            None => slot.colors[0],
                        };
                        let mut tint: gpui::Hsla = tint.into();
                        tint.a *= opacity;
                        let mut run = style.to_run(ch.len_utf8());
                        run.color = tint;
                        run
                    })
                    .collect();
                if !runs.is_empty() {
                    let text: SharedString = slot.option.clone().into();
                    let line = window.text_system().shape_line(text, px(14.), &runs, None);
                    window.with_content_mask(Some(mask), |window| {
                        let _ = line.paint(
                            bounds.origin,
                            px(18.),
                            gpui::TextAlign::Left,
                            None,
                            window,
                            cx,
                        );
                    });
                }
                match search_hint::next_motion(t, slot.resumed) {
                    None => crate::ui::motion::wake_main_paced(window, cx),
                    Some(wait) => {
                        let at = now + wait;
                        if slot
                            .wake_at
                            .is_some_and(|pending| pending <= at && pending > now)
                        {
                            return;
                        }
                        slot.wake_at = Some(at);
                        window
                            .spawn(cx, async move |cx| {
                                cx.background_executor()
                                    .timer(std::time::Duration::from_millis(wait.ceil() as u64 + 1))
                                    .await;
                                let _ = cx.update(|_, cx| super::regions::wake_main(cx));
                            })
                            .detach();
                    }
                }
            },
        )
        .absolute()
        .size_0()
        .into_any_element()
    }

    /// Redraws the field when the placeholder next moves, on the motion clock's `at`.
    fn shop_placeholder_wake(&mut self, at: f64, cx: &mut Context<Self>) {
        if self
            .shop
            .placeholder_wake
            .is_some_and(|pending| pending <= at)
        {
            return;
        }
        self.shop.placeholder_wake = Some(at);
        let wait = (at - crate::ui::motion::now()).max(0.);
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(wait.ceil() as u64 + 1))
                .await;
            this.update(cx, |this, cx| {
                if this.shop.placeholder_wake == Some(at) {
                    this.shop.placeholder_wake = None;
                    if this.shop_active()
                        && !super::regions::wake_kinds(cx, &[super::regions::Kind::ShopHeader])
                    {
                        super::regions::wake_main(cx);
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    /// `F` of module 513513: 8px under the field, its right edge on the field's, the field's width; "Popular
    /// Searches" (`body-xs/semibold`, `text-subtle`) over the words (`body-sm/medium`, `text-strong`), 4px apart.
    fn shop_search_suggestions(&mut self, border: f32, cx: &mut Context<Self>) -> AnyElement {
        let selected = self.shop.suggest_selected;
        let rows: Vec<AnyElement> = self
            .shop
            .suggestions
            .iter()
            .enumerate()
            .map(|(at, key)| {
                div()
                    .id(SharedString::from(format!(
                        "collectibles-search-suggestions-{at}"
                    )))
                    .px(px(8.))
                    .py(px(4.))
                    .rounded(px(8.))
                    .cursor_pointer()
                    .when(selected == Some(at), |row| {
                        row.bg(color("--background-mod-subtle"))
                    })
                    .hover(|row| row.bg(color("--background-mod-subtle")))
                    .on_hover(cx.listener(move |this, inside: &bool, _, cx| {
                        if *inside && this.shop.suggest_selected != Some(at) {
                            this.shop.suggest_selected = Some(at);
                            cx.notify();
                        }
                    }))
                    .on_click(cx.listener(move |this, _, _, cx| this.shop_pick_suggestion(at, cx)))
                    .child(text(14., 18., 500., "--text-strong").child(dc_intl::t(key)))
                    .into_any_element()
            })
            .collect();
        deferred(
            div()
                .id("collectibles-search-suggestions")
                .occlude()
                .absolute()
                .top(px(32. + 8. - border))
                .right(px(-border))
                .w(px(search_hint::WIDE))
                .p(px(8.))
                .rounded(px(8.))
                .bg(color("--background-surface-high"))
                .border(px(1.))
                .border_color(color("--border-subtle"))
                .shadow(vec![super::shadow_high()])
                .flex()
                .flex_col()
                .gap(px(4.))
                // `onMouseDown: preventDefault` keeps the focus in the field; a press anywhere else blurs it, which
                // closes the list (a press in the field opens it again).
                .on_mouse_down(gpui::MouseButton::Left, |_, window, _| {
                    window.prevent_default()
                })
                .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                    this.shop.suggest_dismissed = true;
                    this.shop.suggest_selected = None;
                    cx.notify();
                }))
                .child(
                    div()
                        .px(px(8.))
                        .py(px(4.))
                        .child(text(12., 16., 600., "--text-subtle").child(dc_intl::t("eYMbUC"))),
                )
                .child(div().flex().flex_col().gap(px(4.)).children(rows)),
        )
        .with_priority(2)
        .into_any_element()
    }

    fn shop_upgraded_search(&self) -> bool {
        search_hint::upgraded(self.stores.experiments.variant(search_hint::EXPERIMENT))
    }

    /// `en`: the word goes into the field and runs as a search.
    fn shop_pick_suggestion(&mut self, at: usize, cx: &mut Context<Self>) {
        let Some(word) = self.shop.suggestions.get(at).map(|key| dc_intl::t(key)) else {
            return;
        };
        if let Some(editor) = self.shop.search.clone() {
            editor.update(cx, |editor, _| editor.set_text(word));
        }
        self.shop.suggest_selected = None;
        self.shop_search(word, cx);
    }

    /// The 32px wishlist button: it opens the current user's `FullProfileModal` on `Tab::Wishlist`.
    fn shop_wishlist_button(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let button = div()
            .id("shop-wishlist")
            .parity("shop-wishlist")
            .size(px(32.))
            .flex_none()
            .rounded(px(8.))
            .bg(color("--background-mod-subtle"))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .hover(|button| button.bg(color("--background-mod-strong")))
            .on_click(cx.listener(|this, _, window, cx| this.shop_open_wishlist(window, cx)))
            .child(icon("shop_heart", 16., "--text-default"));
        self.with_tip(
            "shop-wishlist",
            super::tooltip::Tip::text(dc_intl::t!("7lZ31J"), super::tooltip::Side::Bottom),
            button,
            cx,
        )
        .into_any_element()
    }

    /// The balance pill: the Orbs mark and the amount, with the popout of module 986630 on hover.
    fn shop_balance_pill(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let amount = self.shop.balance.unwrap_or(0);
        let unread = self.shop.orb_unread;
        let label = dc_intl::format(
            if unread { "AgMngw" } else { "zPaLL9" },
            &[("balance", dc_intl::Arg::Num(amount as f64))],
        );
        div()
            .id("shop-balance")
            .parity("shop-balance")
            .aria_label(label)
            .relative()
            .flex_none()
            .h(px(32.))
            .px(px(12.))
            .rounded(px(8.))
            .bg(color("--background-mod-subtle"))
            .flex()
            .items_center()
            .gap(px(2.))
            .cursor_pointer()
            .hover(|pill| pill.bg(color("--background-mod-strong")))
            .on_click(cx.listener(|this, _, _, cx| {
                this.shop.close_menu();
                this.toggle_orb_wallet(cx);
            }))
            .child(icon("shop_orb_18", 20., "--text-default"))
            .child(text(16., 20., 600., "--text-default").child(amount.to_string()))
            // `.notificationBadge_0XT54_`: an 8px brand dot at top -1px, inset-inline-end -1px, ringed by a 2px
            // outline of the page's background.
            .when(unread, |pill| {
                pill.child(
                    div()
                        .absolute()
                        .top(px(-1. - 2.))
                        .right(px(-1. - 2.))
                        .size(px(8. + 4.))
                        .rounded_full()
                        .bg(color("--background-base-lower"))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            div()
                                .size(px(8.))
                                .rounded_full()
                                .bg(color("--background-brand")),
                        ),
                )
            })
            .into_any_element()
    }

    /// The header options in order (`useCollectiblesShopNavigationMenuOptions` of module 685491): Featured, Browse, the
    /// Orbs Shop, the Game Shops menu once a storefront lists itself, and Game Servers.
    fn shop_nav_options(&self, window: &Window) -> Vec<NavOption> {
        let mut options = vec![
            NavOption::page("featured", "Featured", Tab::Featured, 62.17),
            NavOption::menu("browse", "Browse", Menu::Browse, 72.95, Some(Tab::Browse)),
            NavOption::page("orbs", "Orbs Shop", Tab::Orbs, 71.97),
        ];
        if !self.shop.game_shops.is_empty() {
            options.push(NavOption::menu(
                "game-shops",
                "Game Shops",
                Menu::GameShops,
                108.23,
                None,
            ));
        }
        options.push(NavOption {
            id: "game-servers",
            label: "Game Servers",
            tab: Some(Tab::GameServers),
            menu: None,
            width: 148.70,
            promotion: None,
        });
        // The promotion's tab: its icon (`size: "sm"`, 18px) 4px from the `body-md/medium` title.
        if let Some(promotion) = deals::nav_tab(&self.shop.promotions) {
            let icon = nav_icon(promotion.icon.as_deref()).map_or(0., |_| 18. + 4.);
            let mut font = gpui::font(super::SANS);
            font.features = super::kerning();
            font.weight = gpui::FontWeight(500.);
            let run = gpui::TextRun {
                len: promotion.title.len(),
                font,
                color: gpui::black(),
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let title = window.text_system().shape_line(
                crate::inline::one_line(&promotion.title),
                px(16.),
                &[run],
                None,
            );
            options.push(NavOption {
                id: "promotion",
                label: "",
                tab: None,
                menu: None,
                width: icon + f32::from(title.width),
                promotion: Some(promotion.clone()),
            });
        }
        options
    }

    /// The options that stay in the row and the ones that moved into More: the row is as wide as the window minus
    /// the sidebars and the toolbar (439.5 at 1280), the gap between options 32.
    fn shop_nav_split(&self, window: &Window) -> (Vec<NavOption>, Vec<NavOption>) {
        let options = self.shop_nav_options(window);
        // 766.5 is the rest of the 1280 window beside a 182px search bar; the wider bar takes its extra width.
        let search = if self.shop_upgraded_search() {
            search_hint::WIDE
        } else {
            search_hint::DEFAULT
        };
        let row = f32::from(window.viewport_size().width) - 766.5 - (search - search_hint::DEFAULT);
        let widths: Vec<f32> = options.iter().map(|option| option.width).collect();
        let last = data::last_visible(&widths, NAV_MORE_WIDTH, 32., row);
        if last + 1 >= options.len() {
            return (options, Vec::new());
        }
        let overflow = options[last + 1..].to_vec();
        (options[..=last].to_vec(), overflow)
    }

    /// The pointer arrives in or leaves a menu's trigger or popout: 100 ms later the menu opens or closes if the
    /// pointer is still there or has left both surfaces.
    pub(super) fn shop_pointer(
        &mut self,
        menu: Menu,
        from_menu: bool,
        inside: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(seq) = self.shop.pointer_update(menu, from_menu, inside) else {
            return;
        };
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(100))
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.shop.apply_menu_timer(seq, menu, inside) {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// The popout under a header entry: 4px below it, left-aligned with it.
    fn shop_menu(
        &mut self,
        window: &Window,
        menu: Menu,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        // What a row shows and does: its label, the icon in front of it, a beta badge, the tab it opens.
        // A promotion's tab in More opens its collection.
        type Row = (
            String,
            Option<String>,
            bool,
            Option<Tab>,
            Option<String>,
            Option<String>,
        );
        let (left, entries): (f32, Vec<Row>) = match menu {
            Menu::Browse => (
                179.,
                // "Offer Eligible" leads while the account holds an earned targeted offer (module 513513 `ei`).
                deals::offer_eligible(&self.shop.promotions)
                    .then_some(OFFER_ELIGIBLE)
                    .into_iter()
                    .chain([
                        "Avatar Decorations",
                        "Nameplates",
                        "Profile Effects",
                        "Profile Frames",
                        "Bundles",
                        "Collabs",
                        "Shop All",
                    ])
                    .map(|label| (label.to_owned(), None, false, Some(Tab::Browse), None, None))
                    .collect(),
            ),
            Menu::GameShops => {
                let games = self.shop.game_shops.clone();
                (
                    self.shop_nav_left(window, "game-shops"),
                    games
                        .into_iter()
                        .map(|game| (game.name, game.icon, false, None, Some(game.id), None))
                        .collect(),
                )
            }
            Menu::More => {
                let (_, overflow) = self.shop_nav_split(window);
                (
                    self.shop_nav_left(window, "more"),
                    overflow
                        .into_iter()
                        .map(|option| {
                            let collection = option
                                .promotion
                                .as_ref()
                                .map(|promotion| promotion.collection_id.clone());
                            let label = match &option.promotion {
                                Some(promotion) => promotion.title.clone(),
                                None => option.label.to_owned(),
                            };
                            (
                                label,
                                None,
                                option.id == "game-servers",
                                option.tab,
                                None,
                                collection,
                            )
                        })
                        .collect(),
                )
            }
            Menu::Balance => return Some(self.shop_balance_popout(cx)),
        };
        let rows: Vec<AnyElement> = entries
            .into_iter()
            .map(|(label, icon_url, beta, tab, game, collection)| {
                let art = icon_url.and_then(|url| self.shop_img_box(&url, 32., 32.));
                let offer = menu == Menu::Browse && label == OFFER_ELIGIBLE;
                let shown = if game.is_some() || collection.is_some() {
                    label.clone()
                } else {
                    dc_intl::tr(&label).to_owned()
                };
                div()
                    .id(SharedString::from(format!("shop-menu-{label}")))
                    .h(px(34.))
                    .px(px(8.))
                    .rounded(px(2.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    // A Game Shops row opens that game's storefront page; Game Servers opens Tab::GameServers.
                    .when(
                        tab.is_some() || game.is_some() || collection.is_some(),
                        |row| {
                            row.cursor_pointer()
                                .hover(|row| row.bg(color("--background-mod-subtle")))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    match (&game, &collection) {
                                        (Some(app), _) => {
                                            this.shop.close_menu();
                                            this.shop_open_game_shop(app, 0, cx);
                                        }
                                        (None, Some(collection)) => {
                                            this.shop.close_menu();
                                            this.shop_open_collection(collection, cx);
                                        }
                                        (None, None) => {
                                            this.shop_menu_choose(menu, &label, tab, cx)
                                        }
                                    }
                                }))
                        },
                    )
                    .children(art.map(|art| {
                        img(art)
                            .size(px(18.))
                            .flex_none()
                            .rounded(px(4.))
                            .object_fit(gpui::ObjectFit::Cover)
                    }))
                    .child(text(14., 18., 600., "--text-strong").child(shown))
                    .when(beta, |row| row.child(beta_badge()))
                    // `trailingIndicator: {type: "icon", icon: TagIcon}`.
                    .when(offer, |row| {
                        row.child(div().flex_1()).child(div().ml(px(8.)).child(icon(
                            "shop_tag",
                            20.,
                            "--interactive-text-default",
                        )))
                    })
                    .into_any_element()
            })
            .collect();
        Some(
            deferred(
                div()
                    .id("shop-menu")
                    .occlude()
                    .absolute()
                    .top(px(HEADER - 4.))
                    .left(px(left))
                    .pt(px(6.))
                    .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                        this.shop_pointer(menu, true, *hovered, cx);
                    }))
                    .on_mouse_down_out(cx.listener(move |this, _, _, cx| {
                        if this.shop.pointer_in_trigger != Some(menu) {
                            this.shop.close_menu();
                            cx.notify();
                        }
                    }))
                    .child(
                        div()
                            .parity("shop-menu")
                            .min_w(px(150.))
                            .p(px(8.))
                            .rounded(px(8.))
                            .bg(color("--background-surface-high"))
                            .border(px(1.))
                            .border_color(color("--border-subtle"))
                            .flex()
                            .flex_col()
                            .children(rows),
                    ),
            )
            .with_priority(2)
            .into_any_element(),
        )
    }

    /// Where a header entry starts inside the header: the shop mark, the 44px margin, the options before it and
    /// their gaps.
    fn shop_nav_left(&self, window: &Window, id: &str) -> f32 {
        let (visible, _) = self.shop_nav_split(window);
        let mut left = 16. + 24. + 44.;
        for option in &visible {
            if option.id == id {
                return left;
            }
            left += option.width + 32.;
        }
        // The More button follows the last visible option.
        left
    }

    fn shop_menu_choose(
        &mut self,
        menu: Menu,
        label: &str,
        tab: Option<Tab>,
        cx: &mut Context<Self>,
    ) {
        self.shop.close_menu();
        if menu == Menu::Browse {
            let kind = match label {
                "Avatar Decorations" => Some("AVATAR_DECORATION"),
                "Nameplates" => Some("NAMEPLATE"),
                "Profile Effects" => Some("PROFILE_EFFECT"),
                "Profile Frames" => Some("PROFILE_FRAME"),
                "Bundles" => Some("BUNDLE"),
                _ => None,
            };
            self.shop.filters = Filters::default();
            if let Some(kind) = kind {
                self.shop.filters.item_types.push(kind.to_owned());
            }
            self.shop.filters.collabs = label == "Collabs";
            // `setOfferEligibleFilter`: the search sends `promotion_filter=true`.
            self.shop.filters.offer_eligible = label == OFFER_ELIGIBLE;
            self.shop_default_sort();
        }
        if let Some(tab) = tab {
            self.shop_set_tab(tab, cx);
        }
        cx.notify();
    }

    /// The balance popout: what Orbs are, and the button to Quest Home.
    fn shop_balance_popout(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let amount = self.shop.balance.unwrap_or(0);
        deferred(
            div()
                .absolute()
                .top(px(HEADER - 6.))
                .right(px(12.))
                .pt(px(4.))
                .child(
                    div()
                        .parity("shop-balance-popout")
                        .occlude()
                        .w(px(280.))
                        .p(px(16.))
                        .rounded(px(8.))
                        .bg(color("--background-surface-high"))
                        .border(px(1.))
                        .border_color(color("--border-subtle"))
                        .flex()
                        .flex_col()
                        .gap(px(12.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .child(icon("shop_orb_18", 20., "--text-strong"))
                                .child(text(16., 20., 600., "--text-strong").child(
                                    dc_intl::format(
                                        "UDwsvL",
                                        &[("orbsCount", amount.to_string().into())],
                                    ),
                                )),
                        )
                        .child(
                            text(14., 18., 400., "--text-default").child(
                                "Complete Quests to earn Orbs, then spend them in the Shop.",
                            ),
                        )
                        .child(
                            div()
                                .id("shop-balance-quests")
                                .h(px(32.))
                                .rounded(px(8.))
                                .bg(color("--background-brand"))
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.shop.close_menu();
                                    this.open_quests(cx);
                                }))
                                .child(
                                    text(14., 18., 500., "--white")
                                        .child(dc_intl::tr("Open Quest Home")),
                                ),
                        ),
                ),
        )
        .with_priority(2)
        .into_any_element()
    }

    /// The heart button opens `FullProfileModal` for the current user directly on `Tab::Wishlist` (module 685491).
    fn shop_open_wishlist(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.shop.wishlist_open = false;
        self.shop.close_menu();
        self.shop.modal = None;
        let order = self.shop.wishlist_order.clone();
        self.shop_need_products(&order);
        self.editor_wishlist_need(&order);
        if let Some(me_id) = self.stores.current_user.as_ref().map(|user| user.id) {
            self.open_full_profile_tab(me_id, super::full_profile::Tab::Wishlist, window, cx);
        } else {
            self.shop.wishlist_open = true;
            self.shop.scroll.set_offset(point(px(0.), px(0.)));
            cx.notify();
        }
    }

    // ---- shared drawing helpers ----

    /// A catalog banner: `object-fit: cover; object-position: left` (`catalogBannerImage` of module 296329). An
    /// image wider than its box keeps its left edge and its height; any other is covered from the centre.
    pub(super) fn shop_cover_left(
        &mut self,
        url: Option<&str>,
        box_aspect: f32,
    ) -> Option<AnyElement> {
        let url = url?;
        let image = self.shop_img_box(url, 865., 865. / box_aspect)?;
        let aspect = if let Some(&cached) = self.shop.img_aspect.get(url) {
            Some(cached)
        } else {
            let measured = image::ImageReader::new(std::io::Cursor::new(image.bytes()))
                .with_guessed_format()
                .ok()
                .and_then(|reader| reader.into_dimensions().ok())
                .filter(|(width, height)| *width > 0 && *height > 0)
                .map(|(width, height)| width as f32 / height as f32);
            if let Some(ratio) = measured {
                self.shop.img_aspect.insert(url.to_owned(), ratio);
            }
            measured
        };
        match aspect {
            Some(aspect) if aspect > box_aspect => Some(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .h_full()
                    .w(relative(aspect / box_aspect))
                    .child(img(image).size_full().object_fit(gpui::ObjectFit::Fill))
                    .into_any_element(),
            ),
            _ => Some(
                img(image)
                    .size_full()
                    .object_fit(gpui::ObjectFit::Cover)
                    .into_any_element(),
            ),
        }
    }

    /// The width over height of a picture, read from its header once.
    pub(super) fn shop_img_aspect(
        &mut self,
        url: &str,
    ) -> Option<(f32, std::sync::Arc<gpui::Image>)> {
        let image = self.shop_img(url)?;
        if let Some(aspect) = self.shop.img_aspect.get(url) {
            return Some((*aspect, image));
        }
        let aspect = image::ImageReader::new(std::io::Cursor::new(image.bytes()))
            .with_guessed_format()
            .ok()
            .and_then(|reader| reader.into_dimensions().ok())
            .filter(|(width, height)| *width > 0 && *height > 0)
            .map(|(width, height)| width as f32 / height as f32)?;
        self.shop.img_aspect.insert(url.to_owned(), aspect);
        Some((aspect, image))
    }

    /// CSS `background-size: cover` (or `object-fit: cover`) with a `background-position` of `anchor` (0 left/top, 0.5
    /// centre, 1 right/bottom), in a box of `width` x `height`: gpui's cover fit always centres, which cut the left
    /// of art the official anchors left (the Dead by Daylight tile lost its logo).
    pub(super) fn shop_cover_at(
        &mut self,
        url: Option<&str>,
        width: f32,
        height: f32,
        anchor: (f32, f32),
    ) -> Option<AnyElement> {
        let url = url?;
        // The decode box: the picture is kept at the size it is drawn at (see `shop_img_box`).
        self.shop_img_box(url, width, height);
        let (aspect, image) = self.shop_img_aspect(url)?;
        let (left, top, drawn_width, drawn_height) =
            data::cover_rect(width, height, aspect, anchor);
        Some(
            div()
                .absolute()
                .left(px(left))
                .top(px(top))
                .w(px(drawn_width))
                .h(px(drawn_height))
                .child(img(image).size_full().object_fit(gpui::ObjectFit::Fill))
                .into_any_element(),
        )
    }

    /// A remote image filling its box, or the box alone while it loads.
    pub(super) fn shop_cover(&mut self, url: Option<&str>) -> Option<AnyElement> {
        let image = self.shop_img(url?)?;
        Some(
            img(image)
                .size_full()
                .object_fit(gpui::ObjectFit::Cover)
                .into_any_element(),
        )
    }
}

/// The width of the More button in the header row (measured in the official header).
const NAV_MORE_WIDTH: f32 = 58.09;

/// One option of the header row: where it goes, its menu if it has one and its measured width.
#[derive(Clone, Debug)]
struct NavOption {
    id: &'static str,
    label: &'static str,
    tab: Option<Tab>,
    menu: Option<Menu>,
    width: f32,
    /// The promotion's own tab, titled by the promotion.
    promotion: Option<deals::NavTab>,
}

impl NavOption {
    fn page(id: &'static str, label: &'static str, tab: Tab, width: f32) -> Self {
        Self {
            id,
            label,
            tab: Some(tab),
            menu: None,
            width,
            promotion: None,
        }
    }

    fn menu(
        id: &'static str,
        label: &'static str,
        menu: Menu,
        width: f32,
        tab: Option<Tab>,
    ) -> Self {
        Self {
            id,
            label,
            tab,
            menu: Some(menu),
            width,
            promotion: None,
        }
    }
}

/// A shop request's key without its ids, for the logs: `shop:skus:<first>:<count>` is `shop:skus`.
fn shop_request_kind(key: &str) -> &str {
    match key.match_indices(':').nth(1) {
        Some((at, _)) => &key[..at],
        None => key,
    }
}

/// The experiment that turns on Orb achievements (`Hy` of module 362862).
const ORBCHIEVEMENTS_EXPERIMENT: &str = "2026-07-orbchievements";

/// `ORB_USER_CHALLENGES_UNREAD_STATE`.
const ORB_UNREAD_ROUTE: &str = "/users/@me/achievements/unread-state";

/// Whether the unread state asks for the dot: a new achievement not yet seen, or one earned and not claimed
/// (`hasUnreadUpdate` of store 673125 before the challenges themselves are loaded).
fn orb_unread(body: &serde_json::Value) -> bool {
    body["has_unread_new_achievement"] == true || body["has_unclaimed_achievements"] == true
}

/// The Browse entry of an earned targeted offer (`hY8Ft1`).
const OFFER_ELIGIBLE: &str = "Offer Eligible";

/// The icon of a promotion's tab (`s` of module 22007): `TagIcon`, `NitroWheelIcon` or `OrbsIcon`.
fn nav_icon(name: Option<&str>) -> Option<&'static str> {
    match name? {
        "TAG" => Some("shop_tag"),
        "NITRO" => Some("nitro_wheel"),
        "ORBS" => Some("shop_orb_18"),
        _ => None,
    }
}

/// The BETA badge of the Game Servers option (`BadgeType.BETA`, the secondary variant).
fn beta_badge() -> impl IntoElement {
    div()
        .h(px(16.))
        .px(px(6.))
        .rounded(px(8.))
        .bg(color("--background-mod-strong"))
        .flex()
        .items_center()
        .child(text(10., 12., 700., "--text-default").child("BETA"))
}

#[cfg(test)]
mod nagbar_tests {
    use super::*;

    #[test]
    fn shop_nagbar_814124_visibility_and_keys() {
        assert!(shop_nagbar_visible(Tab::Featured, false, false));
        assert!(shop_nagbar_visible(Tab::Browse, false, false));
        assert!(!shop_nagbar_visible(Tab::Orbs, false, false));
        assert!(!shop_nagbar_visible(Tab::GameServers, false, false));
        assert!(!shop_nagbar_visible(Tab::Featured, true, false));
        assert!(!shop_nagbar_visible(Tab::Featured, false, true));
        assert_eq!(dc_intl::t("WQdkbb"), "Terms apply.");
        assert!(!dc_intl::t("WAI6xu").is_empty());
    }

    #[test]
    fn orb_pill_dot_follows_the_unread_state() {
        use serde_json::json;
        assert!(!orb_unread(&json!({})));
        assert!(!orb_unread(&json!({
            "has_unread_new_achievement": false,
            "has_unclaimed_achievements": false
        })));
        assert!(orb_unread(&json!({ "has_unread_new_achievement": true })));
        assert!(orb_unread(&json!({ "has_unclaimed_achievements": true })));
        assert!(!orb_unread(&json!({ "fetch_failed": true })));
    }

    #[test]
    fn menu_hover_stays_open_across_trigger_and_popout_and_invalidates_stale_timers() {
        let mut state = State::default();
        // Hover GameShops trigger -> opens after timer fires.
        let open_seq = state
            .pointer_update(Menu::GameShops, false, true)
            .expect("trigger enter schedules open timer");
        assert!(state.apply_menu_timer(open_seq, Menu::GameShops, true));
        assert_eq!(state.menu_open, Some(Menu::GameShops));

        // Move into overlap / popout, then leave trigger: menu remains open.
        let _menu_seq = state
            .pointer_update(Menu::GameShops, true, true)
            .expect("menu enter updates state");
        let leave_trigger_seq = state
            .pointer_update(Menu::GameShops, false, false)
            .expect("trigger leave schedules timer");
        assert!(!state.apply_menu_timer(leave_trigger_seq, Menu::GameShops, false));
        assert_eq!(state.menu_open, Some(Menu::GameShops));

        // Move back up to trigger and leave popout: menu remains open.
        let _reenter_trigger = state.pointer_update(Menu::GameShops, false, true);
        let leave_menu_seq = state
            .pointer_update(Menu::GameShops, true, false)
            .expect("menu leave schedules timer");
        assert!(!state.apply_menu_timer(leave_menu_seq, Menu::GameShops, false));
        assert_eq!(state.menu_open, Some(Menu::GameShops));

        // Start leaving trigger, then immediately enter popout before timer fires:
        // stale timer seq is invalidated.
        let stale_leave_seq = state
            .pointer_update(Menu::GameShops, false, false)
            .expect("leaving trigger schedules timer");
        let _reenter_menu_seq = state
            .pointer_update(Menu::GameShops, true, true)
            .expect("entering menu bumps menu_seq");
        assert!(!state.apply_menu_timer(stale_leave_seq, Menu::GameShops, false));
        assert_eq!(state.menu_open, Some(Menu::GameShops));

        // Leave popout completely -> closes after timer.
        let final_leave_seq = state
            .pointer_update(Menu::GameShops, true, false)
            .expect("leaving menu when trigger empty schedules close");
        assert!(state.apply_menu_timer(final_leave_seq, Menu::GameShops, false));
        assert_eq!(state.menu_open, None);
    }

    #[test]
    fn menu_click_toggle_opens_and_closes_and_cancels_pending_timer() {
        let mut state = State::default();
        let hover_seq = state
            .pointer_update(Menu::GameShops, false, true)
            .expect("hover trigger schedules timer");
        state.toggle_menu(Menu::GameShops);
        assert_eq!(state.menu_open, Some(Menu::GameShops));
        // Stale hover timer from before the click is ignored.
        assert!(!state.apply_menu_timer(hover_seq, Menu::GameShops, true));

        // Second click toggles closed immediately.
        state.toggle_menu(Menu::GameShops);
        assert_eq!(state.menu_open, None);
    }
}
