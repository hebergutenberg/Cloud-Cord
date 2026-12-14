//! The collection-promotion hero of the Shop home (module 686471) and its "Daily deals" calendar (module 60140, the
//! tiles of module 127329): the countdown banner over the hero banner, then a sideways row of days. Sizes and colours
//! follow the stylesheets of the live build: `container_arblTP` and its parts for the countdown,
//! `sequencedOffer*_XBXDcd` for the row and `*_IxwVgM` for the tiles.

use super::data::{CARD, Hero};
use super::deals::{self, CountdownStyle, DayState, HeroPromotion, Tile};
use super::{Root, color, icon, text};
use crate::parity::Parity;
use gpui::{
    AnyElement, ClickEvent, Context, IntoElement, ObjectFit, SharedString, Window, div, img,
    linear_color_stop, linear_gradient, point, prelude::*, px,
};

/// `--custom-door-background`: `linear-gradient(180deg, #295dc9, #7492cf)`.
const DOOR_TOP: u32 = 0x295dc9ff;
const DOOR_BOTTOM: u32 = 0x7492cfff;
/// `--custom-day-number-fill`.
const DAY_NUMBER_FILL: u32 = 0x0c4785ff;
/// `--custom-reveal-date-fade-color`, and its large-square value.
const REVEAL_FADE: u32 = 0xb1dbecff;
const REVEAL_FADE_LARGE: u32 = 0x295479ff;
/// `--custom-calendar-door-bump`: `calc(var(--space-16) - 2px)`.
const DOOR_BUMP: f32 = 14.;

/// The countdown's digit tiles as the Shop's scroller laid them out: the main view draws their digits over them
/// each second, so the scroller (a cached region) is built again only when the tiles themselves change.
#[derive(Default)]
pub(crate) struct CountdownSlots {
    /// When the countdown runs out.
    ends_at: i64,
    /// The digits in each group when the tiles were built (`countdown_groups`).
    shape: Vec<usize>,
    /// `heading-xl/semibold` in the look's numeral colour.
    numeral: Option<gpui::Hsla>,
    /// Each tile (its digit's place, counting from the first group) with its bounds and clip.
    tiles: Vec<(
        usize,
        gpui::Bounds<gpui::Pixels>,
        gpui::ContentMask<gpui::Pixels>,
    )>,
}

impl CountdownSlots {
    /// Forgets the tiles: the scroller is being built again and lays out the ones it still shows.
    pub(crate) fn clear(&mut self) {
        self.numeral = None;
        self.shape.clear();
        self.tiles.clear();
    }

    /// Whether the tiles laid out still fit the countdown at `now` (the same groups of the same lengths).
    fn fits(&self, now: i64) -> bool {
        self.numeral.is_some() && self.shape == shape_at(self.ends_at, now)
    }
}

/// The lengths of the countdown's digit groups at `now`.
fn shape_at(ends_at: i64, now: i64) -> Vec<usize> {
    deals::countdown_groups(deals::countdown(now, ends_at))
        .iter()
        .map(|group| group.chars().count())
        .collect()
}

pub(super) fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_millis() as i64)
}

/// The colours a countdown style sets (`light_arblTP`, `dark_arblTP`/`gradientV1_arblTP`, `transparent_arblTP`):
/// border, background, digit tile, numeral, colon and copy.
struct Look {
    framed: bool,
    border: &'static str,
    background: gpui::Rgba,
    tile: &'static str,
    numeral: &'static str,
    colon: &'static str,
    copy: &'static str,
}

fn look(style: CountdownStyle) -> Look {
    match style {
        CountdownStyle::Light => Look {
            framed: true,
            border: "--opacity-black-8",
            background: gpui::rgba(0xffffff80),
            tile: "--neutral-95",
            numeral: "--text-overlay-light",
            colon: "--neutral-95",
            copy: "--neutral-95",
        },
        CountdownStyle::Dark | CountdownStyle::GradientV1 => Look {
            framed: true,
            border: "--border-subtle",
            background: gpui::rgba(0x00000080),
            tile: "--white",
            numeral: "--text-overlay-dark",
            colon: "--white",
            copy: "--neutral-2",
        },
        CountdownStyle::Transparent => Look {
            framed: false,
            border: "--border-subtle",
            background: gpui::rgba(0x00000000),
            tile: "--white",
            numeral: "--text-overlay-dark",
            colon: "--white",
            copy: "--neutral-2",
        },
    }
}

/// The `overlay-primary` / `overlay-secondary` button at size `md` (`md_F7qvhY`): 40 tall with its 1px border,
/// 15px across, at least 100 wide, `body-md/medium`.
fn overlay_md_button(id: SharedString, label: &str, primary: bool) -> gpui::Stateful<gpui::Div> {
    let (bg, hover, border, tint) = if primary {
        (
            "--control-overlay-primary-background-default",
            "--control-overlay-primary-background-hover",
            "--control-overlay-primary-border-default",
            "--control-overlay-primary-text-default",
        )
    } else {
        (
            "--control-overlay-secondary-background-default",
            "--control-overlay-secondary-background-hover",
            "--control-overlay-secondary-border-default",
            "--control-overlay-secondary-text-default",
        )
    };
    div()
        .id(id)
        .flex_none()
        .h(px(40.))
        .min_w(px(100.))
        .px(px(15.))
        .rounded(px(8.))
        .border_1()
        .border_color(color(border))
        .bg(color(bg))
        .hover(move |button| button.bg(color(hover)))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .child(text(16., 20., 500., tint).child(label.to_owned()))
}

impl Root {
    /// The countdown the hero of `hero` shows now, unless the one that just ran out is still in the answer
    /// (`handlePromotionEnd` of module 643306).
    pub(super) fn shop_hero_promotion(&self, hero: &Hero) -> Option<HeroPromotion> {
        let promotion = deals::hero_promotion(&self.shop.promotions, &hero.category, now_ms())?;
        (self.shop.promotion_ended != Some(promotion.ends_at)).then_some(promotion)
    }

    /// The countdown banner (`B` of module 686471): the digit tiles, the promotion's line and, when the promotion asks
    /// for it, the overlay button that opens the collection.
    pub(super) fn shop_countdown_banner(
        &mut self,
        promotion: &HeroPromotion,
        collection_name: &str,
        category: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.shop_countdown_tick(cx);
        let look = look(promotion.style);
        let parts = deals::countdown(now_ms(), promotion.ends_at);
        let groups = deals::countdown_groups(parts);
        let slots = self.shop.countdown_slots.clone();
        {
            let mut slots = slots.borrow_mut();
            slots.ends_at = promotion.ends_at;
            slots.shape = groups.iter().map(|group| group.chars().count()).collect();
            slots.numeral = Some(color(look.numeral).into());
            slots.tiles.clear();
        }
        let mut place = 0;
        let mut digits = div()
            .flex()
            .items_center()
            .gap(px(6.))
            .when(promotion.left, |row| row.self_start())
            .when(!promotion.left, |row| row.self_center());
        for (index, group) in groups.iter().enumerate() {
            if index > 0 {
                // `colon_arblTP`: two 6px dots in a 6 x 16 column.
                let dot = || div().size(px(6.)).rounded_full().bg(color(look.colon));
                digits = digits.child(
                    div()
                        .w(px(6.))
                        .h(px(16.))
                        .flex()
                        .flex_col()
                        .justify_between()
                        .child(dot())
                        .child(dot()),
                );
            }
            let mut tiles = div().flex().gap(px(2.));
            for _ in group.chars() {
                // `digitTile_arblTP`: 22 x 32, radius 6, `heading-xl/semibold`. The digit itself is drawn by the main
                // view (`shop_countdown_digits`) where this tile was laid out.
                let slots = slots.clone();
                let at = place;
                place += 1;
                tiles = tiles.child(
                    div()
                        .w(px(22.))
                        .h(px(32.))
                        .rounded(px(6.))
                        .bg(color(look.tile))
                        .child(
                            gpui::canvas(
                                move |bounds, window, _| {
                                    slots.borrow_mut().tiles.push((
                                        at,
                                        bounds,
                                        window.content_mask(),
                                    ));
                                },
                                |_, _, _, _| {},
                            )
                            .size_full(),
                        ),
                );
            }
            digits = digits.child(tiles);
        }
        let line = match promotion.percent_off {
            Some(percent) => dc_intl::format(
                "ibsiKg",
                &[
                    ("percent", dc_intl::Arg::Num(percent as f64)),
                    ("collectionName", collection_name.into()),
                ],
            ),
            None => dc_intl::t("4AE45b").to_owned(),
        };
        let cta_label = if promotion.percent_off.is_some() {
            dc_intl::t("5GoOlx")
        } else {
            dc_intl::t("vEZeL1")
        };
        let target = category.to_owned();
        div()
            .parity("shop-countdown-banner")
            .flex_none()
            .w(px(292.))
            .flex()
            .flex_col()
            .gap(px(10.))
            .when(look.framed, |banner| {
                banner
                    .p(px(16.))
                    .rounded(px(16.))
                    .border(px(2.))
                    .border_color(color(look.border))
                    .bg(look.background)
            })
            .child(digits)
            .child(
                text(16., 20., 600., look.copy)
                    .when(!promotion.left, |copy| copy.text_center())
                    .child(line),
            )
            .when(promotion.show_cta, |banner| {
                banner.child(
                    overlay_md_button("shop-countdown-cta".into(), cta_label, true)
                        .w_full()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.shop_open_collection(&target, cx);
                        })),
                )
            })
            .into_any_element()
    }

    /// Redraws once a second while a countdown is on screen (`useInterval(..., 1000)` of module 686471); when it runs
    /// out the promotion is hidden and the promotions are read again (module 628147 refetches after an end).
    fn shop_countdown_tick(&mut self, cx: &mut Context<Self>) {
        if self.shop.countdown_ticking {
            return;
        }
        self.shop.countdown_ticking = true;
        cx.spawn(async move |this, cx| {
            loop {
                // Wake on the next whole second of the clock, which is when the digits change.
                let wait = 1_000 - now_ms().rem_euclid(1_000);
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(wait as u64 + 5))
                    .await;
                let Ok(keep) = this.update(cx, |this, cx| {
                    let hero = this.shop.home.blocks.iter().find_map(|block| match block {
                        super::data::Block::Hero(hero) => Some((**hero).clone()),
                        _ => None,
                    });
                    let promotion = hero
                        .as_ref()
                        .and_then(|hero| this.shop_hero_promotion(hero));
                    let keep = this.shop_active() && promotion.is_some();
                    if let Some(promotion) = promotion
                        && deals::countdown_done(deals::countdown(now_ms(), promotion.ends_at))
                    {
                        this.shop.promotion_ended = Some(promotion.ends_at);
                        this.shop_refresh_promotions();
                    }
                    if keep {
                        // The digits are the main view's own drawing: while the tiles still fit, the scroller and
                        // the regions beside it keep their frames; otherwise the scroller lays the tiles out again.
                        let fits = this.shop.countdown_slots.borrow().fits(now_ms());
                        if fits
                            || !super::super::regions::wake_kinds(
                                cx,
                                &[super::super::regions::Kind::Shop],
                            )
                        {
                            super::super::regions::wake_main(cx);
                        }
                    } else {
                        this.shop.countdown_ticking = false;
                    }
                    keep
                }) else {
                    return;
                };
                if !keep {
                    return;
                }
            }
        })
        .detach();
    }

    /// The countdown's digits over the tiles the scroller laid out (`CountdownSlots`), at the current second; nothing
    /// when the tiles no longer fit it (the scroller is then built again).
    pub(super) fn shop_countdown_digits(&self) -> AnyElement {
        let slots = self.shop.countdown_slots.clone();
        gpui::canvas(
            |_, _, _| {},
            move |_, _, window, cx| {
                let slots = slots.borrow();
                let now = now_ms();
                let Some(numeral) = slots.numeral.filter(|_| slots.fits(now)) else {
                    return;
                };
                let digits: Vec<char> =
                    deals::countdown_groups(deals::countdown(now, slots.ends_at))
                        .concat()
                        .chars()
                        .collect();
                let mut style = window.text_style();
                style.font_size = px(20.).into();
                style.line_height = px(24.).into();
                style.font_weight = gpui::FontWeight(600.);
                style.color = numeral;
                let line_height = px(24.);
                for (at, bounds, mask) in &slots.tiles {
                    let Some(digit) = digits.get(*at) else {
                        continue;
                    };
                    let text: SharedString = digit.to_string().into();
                    let run = style.to_run(text.len());
                    let line = window.text_system().shape_line(text, px(20.), &[run], None);
                    // Centred in the tile, as its flex box centres the 24px line.
                    let origin = point(
                        bounds.left() + (bounds.size.width - line.width) / 2.,
                        bounds.top() + (bounds.size.height - line_height) / 2.,
                    );
                    window.with_content_mask(Some(*mask), |window| {
                        let _ = line.paint(
                            origin,
                            line_height,
                            gpui::TextAlign::Left,
                            None,
                            window,
                            cx,
                        );
                    });
                }
            },
        )
        .absolute()
        .size_0()
        .into_any_element()
    }

    /// Reads the promotions and the calendar again.
    pub(super) fn shop_refresh_promotions(&mut self) {
        for key in ["shop:promotions", "shop:sequenced"] {
            self.requested.remove(key);
            self.fetched.remove(key);
        }
        self.shop_request("shop:promotions", deals::promotions_route());
        self.shop_request("shop:sequenced", deals::SEQUENCED_OFFERS_ROUTE.to_owned());
    }

    /// The calendar row under a sequenced-offer hero (`R` of module 60140), or `None` when the hero shows its cards
    /// as usual. `Some(None)` is the calendar still loading: the usual row of skeleton cards.
    pub(super) fn shop_daily_deals(
        &mut self,
        hero: &Hero,
        section: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Option<AnyElement>> {
        let collection = hero.category.clone();
        let gate = self.stores.experiments.variant(deals::CAROUSEL_EXPERIMENT) == Some(1);
        let decision = (
            self.shop.sequenced_fetched,
            self.shop.sequenced.is_some(),
            self.shop
                .sequenced
                .as_ref()
                .and_then(|offers| offers.collection_id.as_deref())
                == Some(collection.as_str()),
            gate,
        );
        if self.shop.daily_deals_logged != Some(decision) {
            self.shop.daily_deals_logged = Some(decision);
            let (fetched, returned, matches_hero, gate) = decision;
            tracing::debug!(
                fetched,
                returned,
                matches_hero,
                gate,
                "shop daily deals: sequenced offer and experiment gate"
            );
        }
        if !gate {
            return None;
        }
        let now = now_ms();
        let open = deals::open_position(&self.shop.promotions, &collection, now);
        let offers = match &self.shop.sequenced {
            Some(offers) if offers.collection_id.as_deref() == Some(collection.as_str()) => {
                offers.clone()
            }
            // `T`: the calendar was never read yet, so the row waits for it.
            _ if !self.shop.sequenced_fetched => return Some(None),
            _ => return None,
        };
        if !deals::calendar_live(&offers, open.is_some(), now) {
            return None;
        }
        let products: Vec<String> = self
            .shop
            .home
            .categories
            .iter()
            .find(|category| category.sku_id == collection)?
            .products
            .iter()
            .map(|product| product.sku_id.clone())
            .collect();
        let user = self
            .stores
            .current_user
            .as_ref()
            .map(|user| user.id.to_string())
            .unwrap_or_default();
        let revealed = open.is_some_and(|position| {
            self.shop_reveals()
                .is_revealed(&user, &collection, position)
        });
        let tiles = deals::tiles(&offers, &products, open, revealed);
        self.shop_need_products(
            &tiles
                .iter()
                .filter_map(|tile| tile.sku.clone())
                .collect::<Vec<_>>(),
        );
        let key = format!("deals-{collection}");
        // `initialScrollIndex`: the first time the row is drawn it starts one day before the open one.
        if self.shop.deals_scrolled.as_deref() != Some(key.as_str())
            && let Some(index) = deals::initial_scroll_index(&tiles, open)
        {
            let handle = self.shop.shelves.entry(key.clone()).or_default().clone();
            handle.set_offset(point(
                px(-(index as f32 * (CARD + super::data::GAP))),
                px(0.),
            ));
            self.shop.deals_scrolled = Some(key.clone());
        }
        let items: Vec<AnyElement> = tiles
            .iter()
            .map(|tile| self.shop_deal_tile(tile, &collection, window, cx))
            .collect();
        let row = self.shop_scroll_row(&key, items, section, true, 20., window, cx);
        let help = offers.help_center_article_id.clone();
        let view_all = collection.clone();
        // `sequenced-offer` variant of module 251256: `heading-lg/medium` in `text-overlay-light` with a soft shadow,
        // the help icon, and the `overlay-secondary` button, laid along the row's top edge
        // (`sequencedOfferHeader_XBXDcd`: 8px above it, from 7px in to the end of the fourth card).
        let header_right = (section - 4. * CARD - 3. * super::data::GAP).max(0.);
        let header = div()
            .absolute()
            .bottom(gpui::relative(1.))
            .left(px(7.))
            .right(px(header_right))
            .mb(px(8.))
            .flex()
            .items_end()
            .justify_between()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .child(text(20., 24., 500., "--text-overlay-light").child(dc_intl::t("a05zGh")))
                    .children(help.map(|article| {
                        div()
                            .id("shop-deals-help")
                            .aria_label(dc_intl::t("vaqebJ"))
                            .cursor_pointer()
                            .flex()
                            .child(icon("circle_info", 16., "--icon-overlay-light"))
                            .on_click(move |_, _, cx| {
                                if cfg!(test) || cfg!(feature = "capture") {
                                    crate::inert::note("skipped opening the browser");
                                    return;
                                }
                                // `getArticleURL` of module 975571.
                                cx.open_url(&format!(
                                    "https://support.discord.com/hc/en-us/articles/{article}"
                                ));
                            })
                    })),
            )
            .child(
                overlay_md_button("shop-deals-view-all".into(), dc_intl::t("kJSKt+"), false)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.shop_open_collection(&view_all, cx);
                    })),
            );
        Some(Some(
            div()
                .parity("shop-daily-deals")
                .relative()
                // `.collectionSaleHeroHeader + .sequencedOfferCarousel`: 79px below the header.
                .mt(px(79.))
                .child(header)
                .child(row)
                .into_any_element(),
        ))
    }

    /// The persisted reveals, read on first use.
    fn shop_reveals(&mut self) -> &deals::Reveals {
        self.shop.reveals.get_or_insert_with(|| {
            deals::Reveals::from_persisted(crate::storage::get(deals::REVEAL_STORE_KEY).as_ref())
        })
    }

    /// "Reveal the deal!" (`cb` of module 969935): marks the day revealed for this account, locally. The official
    /// client sends nothing for it.
    pub(super) fn shop_reveal_day(
        &mut self,
        collection: &str,
        position: i64,
        cx: &mut Context<Self>,
    ) {
        let Some(user) = self
            .stores
            .current_user
            .as_ref()
            .map(|user| user.id.to_string())
        else {
            return;
        };
        self.shop_reveals();
        let Some(reveals) = self.shop.reveals.as_mut() else {
            return;
        };
        if reveals.reveal(&user, collection, position) {
            crate::storage::set(deals::REVEAL_STORE_KEY, reveals.to_persisted());
        }
        cx.notify();
    }

    /// One day of the calendar (module 127329 on the home surface: every shape drawn as a 246px square).
    fn shop_deal_tile(
        &mut self,
        tile: &Tile,
        collection: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if tile.state == DayState::Revealed {
            return match &tile.sku {
                Some(sku) => self.shop_card(sku, Some(CARD), window, cx),
                None => div().w(px(CARD)).h(px(CARD)).into_any_element(),
            };
        }
        let id = SharedString::from(format!("shop-deal-day-{}", tile.day));
        let hovered = self.shop.hover_tile == Some(tile.day);
        let art = |this: &mut Root, url: &Option<String>| {
            url.as_deref()
                .and_then(|url| this.shop_img_box(url, CARD, CARD))
        };
        let locked = art(self, &tile.locked);
        let hint = if matches!(tile.state, DayState::Hint | DayState::Openable) {
            art(self, &tile.hint)
        } else {
            None
        };
        let door = |raised: bool| {
            div()
                .absolute()
                .inset_0()
                .bg(linear_gradient(
                    180.,
                    linear_color_stop(gpui::rgba(DOOR_TOP), 0.),
                    linear_color_stop(gpui::rgba(DOOR_BOTTOM), 1.),
                ))
                .children(locked.clone().map(|image| {
                    img(image)
                        .absolute()
                        .inset_0()
                        .size_full()
                        .object_fit(ObjectFit::Cover)
                }))
                .children(hint.clone().map(|image| {
                    img(image)
                        .absolute()
                        .inset_0()
                        .size_full()
                        .object_fit(ObjectFit::Cover)
                }))
                .child(day_number(tile.day, raised, tile.large_square))
        };
        let hover_listener = {
            let day = tile.day;
            cx.listener(move |this, inside: &bool, _, cx| {
                let now = inside.then_some(day);
                if (*inside || this.shop.hover_tile == Some(day)) && this.shop.hover_tile != now {
                    this.shop.hover_tile = now;
                    cx.notify();
                }
            })
        };
        let base = div()
            .id(id)
            .relative()
            .flex_none()
            .w(px(CARD))
            .h(px(CARD))
            .rounded(px(8.))
            .on_hover(hover_listener);
        match tile.state {
            DayState::Openable => {
                let collection = collection.to_owned();
                let day = tile.day;
                let tile_collection = collection.clone();
                let reveal = cx.listener(move |this, _: &ClickEvent, _, cx| {
                    cx.stop_propagation();
                    this.shop_reveal_day(&collection, day, cx);
                });
                let reveal_tile = cx.listener(move |this, _: &ClickEvent, _, cx| {
                    cx.stop_propagation();
                    this.shop_reveal_day(&tile_collection, day, cx);
                });
                // `.openableTile:hover > .openableDoor > .raisedDoor`: lifted by the bump in 0.2s.
                let lift = crate::ui::motion::value(
                    crate::ui::motion::key(&("shop-deal-door", tile.day)),
                    if hovered { 1. } else { 0. },
                    crate::ui::motion::Css::new(
                        if hovered { 200. } else { 220. },
                        crate::ui::motion::Ease::EaseOut,
                    ),
                );
                base.aria_label(dc_intl::format(
                    "zzDQv3",
                    &[("day", dc_intl::Arg::Num(tile.day as f64))],
                ))
                .cursor_pointer()
                .bg(color("--background-base-low"))
                // `outline: 2px solid var(--border-subtle); outline-offset: -2px`.
                .border(px(2.))
                .border_color(color("--border-subtle"))
                .flex()
                .flex_col()
                .on_click(reveal_tile)
                .child(
                    div()
                        .relative()
                        .flex_1()
                        .min_h(px(0.))
                        .overflow_hidden()
                        .rounded_t(px(8.))
                        .child(
                            div()
                                .absolute()
                                .left_0()
                                .right_0()
                                .top(px(-DOOR_BUMP * lift))
                                .bottom(px(DOOR_BUMP * lift))
                                .child(door(true)),
                        ),
                )
                .child(
                    // `revealStrip_IxwVgM`: the brand strip with 12px around the full-width button.
                    div().p(px(12.)).bg(color("--background-brand")).child(
                        overlay_md_button(
                            SharedString::from(format!("shop-deal-reveal-{day}")),
                            dc_intl::t("1PdKvg"),
                            true,
                        )
                        .w_full()
                        .on_click(reveal),
                    ),
                )
                .into_any_element()
            }
            DayState::Hint | DayState::Locked => {
                let date = tile
                    .reveal_date
                    .and_then(|at| deals::reveal_date_label(at, &chrono::Local));
                let label = match &date {
                    Some(date) => dc_intl::format(
                        "jz3aVY",
                        &[
                            ("day", dc_intl::Arg::Num(tile.day as f64)),
                            ("date", date.as_str().into()),
                        ],
                    ),
                    None => {
                        dc_intl::format("EeYnVZ", &[("day", dc_intl::Arg::Num(tile.day as f64))])
                    }
                };
                // `revealDateLabel` and `revealDateFade` come in over 0.2s on hover.
                let shown = crate::ui::motion::value(
                    crate::ui::motion::key(&("shop-deal-date", tile.day)),
                    if hovered && date.is_some() { 1. } else { 0. },
                    crate::ui::motion::Css::new(200., crate::ui::motion::Ease::EaseOut),
                );
                let fade = gpui::rgba(if tile.large_square {
                    REVEAL_FADE_LARGE
                } else {
                    REVEAL_FADE
                });
                base.aria_label(label)
                    .overflow_hidden()
                    .child(door(false))
                    .when_some(date.filter(|_| shown > 0.005), |tile_box, date| {
                        tile_box
                            .child(
                                div()
                                    .absolute()
                                    .left_0()
                                    .right_0()
                                    .bottom_0()
                                    .h(px(110.))
                                    .opacity(shown)
                                    .bg(linear_gradient(
                                        180.,
                                        linear_color_stop(gpui::Rgba { a: 0., ..fade }, 0.),
                                        linear_color_stop(fade, 1.),
                                    )),
                            )
                            .child(
                                div()
                                    .absolute()
                                    .left(px(8.))
                                    .right(px(8.))
                                    .bottom(px(8. - 48. * (1. - shown)))
                                    .min_h(px(40.))
                                    .px(px(15.))
                                    .py(px(7.))
                                    .rounded(px(8.))
                                    .border_1()
                                    .border_color(color("--control-overlay-primary-border-default"))
                                    .bg(color("--control-overlay-primary-background-default"))
                                    // `--custom-reveal-date-label-opacity: 0.5`.
                                    .opacity(0.5 * shown)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(
                                        text(
                                            16.,
                                            20.,
                                            500.,
                                            "--control-overlay-primary-text-default",
                                        )
                                        .text_center()
                                        .child(
                                            dc_intl::format(
                                                "GwQvTT",
                                                &[("date", date.as_str().into())],
                                            ),
                                        ),
                                    ),
                            )
                    })
                    .into_any_element()
            }
            DayState::Revealed => unreachable!("drawn as its product card above"),
        }
    }
}

/// `dayNumber_IxwVgM` at a 246px tile (`--custom-day-number-unit` is 1px there): the day in the Nitro face, 80px
/// bold, at 50% (fully opaque on a raised door), 8px in and 9.5px up from the corner.
fn day_number(day: i64, raised: bool, large_square: bool) -> AnyElement {
    let fill = if large_square {
        gpui::rgba(0xffffffff)
    } else {
        gpui::rgba(DAY_NUMBER_FILL)
    };
    div()
        .absolute()
        .left(px(8.))
        .bottom(px(9.5))
        .h(px(85.))
        .min_w(px(72.))
        .pb(px(5.))
        .pl(px(6.16))
        .pr(px(5.5))
        .flex()
        .flex_col()
        .items_center()
        .opacity(if raised { 1. } else { 0.5 })
        .child(
            div()
                .font_family(super::super::nitro::NITRO_FONT)
                .font_weight(gpui::FontWeight(700.))
                .text_size(px(80.))
                .line_height(px(80.))
                .text_color(fill)
                .child(day.to_string()),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_laid_out_tiles_fit_until_the_days_group_goes() {
        let end = 86_400_000 + 5_000;
        let mut slots = CountdownSlots {
            ends_at: end,
            shape: shape_at(end, 0),
            numeral: Some(gpui::black()),
            tiles: Vec::new(),
        };
        assert_eq!(slots.shape, vec![2, 2, 2, 2]);
        // A second later only the digits changed: the main view redraws them over the same tiles.
        assert!(slots.fits(1_000));
        // Under a day the days group goes: the scroller lays the tiles out again.
        assert!(!slots.fits(10_000));
        slots.clear();
        assert!(!slots.fits(1_000));
    }
}
