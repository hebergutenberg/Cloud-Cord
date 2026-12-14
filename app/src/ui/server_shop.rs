//! Server Shop storefront modal/view (module 38137) and Product Listing Card (module 500770):
//! Products & Server Subscriptions tabs, Downloadable + Role cards, creator promo state, and
//! preview removal banner.

use super::{Root, color, icon};
use dc_state::Id;
use gpui::{
    AnyElement, Context, FontWeight, IntoElement, SharedString, deferred, div, prelude::*, px, rgba,
};

pub(super) const KEY_PREFIX: &str = "server-shop:";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ServerShopTab {
    Products,
    Subscriptions,
}

#[derive(Clone, Debug)]
#[allow(dead_code)]
pub(crate) struct ServerShopProduct {
    pub id: String,
    pub name: String,
    pub price: String,
    pub is_bundle: bool,
    pub description: String,
    /// Downloadable attachments `(id, filename, size_bytes)` (module 733230 / 59375).
    pub attachments: Vec<(String, String, u64)>,
    /// Optional included server role `(name, rgb_color)` (module 733230 / 411342).
    pub role: Option<(String, u32)>,
    /// Whether the viewer already owns this product listing.
    pub has_entitlement: bool,
    /// Optional product cover image URL (module 500770 `img__15efM`).
    pub image_url: Option<String>,
    /// Whether this product listing is an unpublished draft (`draftBadge__15efM`, `vosPk5`).
    pub is_draft: bool,
    /// Whether to show the `"Purchase to Unlock"` lock overlay on the thumbnail (`YmIiSe`).
    pub show_unlock_badge: bool,
    /// Whether this product listing is published (`published == false` triggers module 558067 alert).
    pub published: bool,
}

/// Formatted product listing price with `"$——"` (`4uLhAp`) fallback (module 500770).
pub(crate) fn server_shop_product_price_display(price: &str) -> SharedString {
    if price.trim().is_empty() {
        SharedString::from(dc_intl::t("4uLhAp"))
    } else {
        SharedString::from(price.to_owned())
    }
}

/// Accessible label for a Server Shop product listing card (`e+TmJa`, module 500770).
pub(crate) fn server_shop_product_card_aria(product_name: &str) -> String {
    dc_intl::format(
        "e+TmJa",
        &[(
            "productName",
            dc_intl::Arg::Str(std::borrow::Cow::Borrowed(product_name)),
        )],
    )
}

/// Server Product Info Modal state (`GUILD_PRODUCT_LISTING_INFO_MODAL`, module 733230).
#[derive(Clone, Debug)]
pub(crate) struct ServerProductInfoModal {
    pub product: ServerShopProduct,
    pub contents_expanded: bool,
}

/// Report a Server Shop Listing SKU dialog state (module 200073: `avKMZo`, `+78Pfm`, `ETE/oC`,
/// `jkvpmk`, `sUvCKU`, `7KJnk0`).
#[derive(Clone, Debug)]
pub(crate) struct ServerShopReportModal {
    pub sku_name: String,
    pub submitted: bool,
}

/// Module 324269 / 284683 (`aq`): Server Shop product listing sort options in official menu order `[4, 2, 3, 1]`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum ServerShopSort {
    #[default]
    NewestArrivals = 4,
    PriceAsc = 2,
    PriceDesc = 3,
    Name = 1,
}

impl ServerShopSort {
    pub(crate) const MENU_ORDER: [Self; 4] = [
        Self::NewestArrivals,
        Self::PriceAsc,
        Self::PriceDesc,
        Self::Name,
    ];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::NewestArrivals => dc_intl::t("5tzSRP"),
            Self::PriceAsc => dc_intl::t("WWIr54"),
            Self::PriceDesc => dc_intl::t("WlSInQ"),
            Self::Name => dc_intl::t("uOU7P1"),
        }
    }
}

/// Parses a formatted price string like `"$4.99"` to minor cents for module 324269 price sorting.
pub(crate) fn parse_product_price_cents(price: &str) -> u64 {
    let digits: String = price
        .chars()
        .filter(|c| c.is_ascii_digit() || *c == '.')
        .collect();
    digits
        .parse::<f64>()
        .ok()
        .map_or(u64::MAX, |v| (v * 100.).round() as u64)
}

/// Module 324269: returns indices into `products` sorted according to `sort`.
pub(crate) fn sorted_server_shop_indices(
    products: &[ServerShopProduct],
    sort: ServerShopSort,
) -> Vec<usize> {
    let mut indices: Vec<usize> = (0..products.len()).collect();
    match sort {
        ServerShopSort::NewestArrivals => {}
        ServerShopSort::PriceAsc => {
            indices.sort_by_key(|&i| parse_product_price_cents(&products[i].price));
        }
        ServerShopSort::PriceDesc => {
            indices.sort_by(|&a, &b| {
                parse_product_price_cents(&products[b].price)
                    .cmp(&parse_product_price_cents(&products[a].price))
            });
        }
        ServerShopSort::Name => {
            indices.sort_by(|&a, &b| {
                products[a]
                    .name
                    .to_lowercase()
                    .cmp(&products[b].name.to_lowercase())
            });
        }
    }
    indices
}

#[derive(Clone, Debug)]
#[allow(dead_code)]
pub(crate) struct ServerShopModal {
    pub guild_id: Id,
    pub guild_name: String,
    pub tab: ServerShopTab,
    pub products: Vec<ServerShopProduct>,
    pub is_creator_preview: bool,
    pub is_tab_layout: bool,
    pub promo_dismissed: bool,
    /// Active Product Info detail dialog (module 733230).
    pub detail: Option<ServerProductInfoModal>,
    /// Active Report Listing SKU dialog (module 200073).
    pub report: Option<ServerShopReportModal>,
    /// Active Unavailable Product alert (module 558067: `wLrh03`, `DW9yJj`, `BddRzS`).
    pub unavailable_alert: bool,
    /// Full guild Server Shop description (`GET /guilds/{id}/role-subscriptions/settings`, module 13197).
    pub description: Option<String>,
    /// Active Server Shop Description modal (module 13197: `xPum5Q`, `D98gRz`, `wdo1oB`).
    pub description_modal_open: bool,
    /// Module 324269: active & default Server Shop listings sort + popout menu open flag.
    pub sort_option: ServerShopSort,
    pub default_sort_option: ServerShopSort,
    pub sort_menu_open: bool,
}

/// Module 724609 (`.draftBadge_jGF6_I` + `805251.E` warning `Badge`, `vosPk5` "Draft"):
/// unpublished creator monetization badge shared by Server Shop products (`500770`) and
/// Role Subscription tier cards (`31637`).
pub(super) fn creator_draft_badge() -> gpui::Div {
    div()
        .flex()
        .items_center()
        .px(px(8.))
        .py(px(2.))
        .rounded_full()
        .bg(color("--badge-warning-background"))
        .border_1()
        .border_color(color("--badge-warning-border"))
        .text_size(px(12.))
        .line_height(px(16.))
        .font_weight(FontWeight(600.))
        .text_color(color("--badge-warning-text"))
        .child(dc_intl::t("vosPk5"))
}

impl Root {
    /// Server Shop Product Listing Card (module 500770 `A`):
    /// - 187px thumbnail (`#2b2c31`) with optional `"Purchase to Unlock"` (`YmIiSe`) and `"Draft"` (`vosPk5`) badges
    /// - Title, truncated description + `"See full description"` (`5fmYjW`, stops propagation -> info modal)
    /// - Inline `411342` role pill (`RnyseL` `"Role:"`) when a role is included
    /// - Footer with price (`--interactive-text-active`, `"$——"` `4uLhAp` fallback), product type, and action CTA
    fn server_shop_product_card(
        &self,
        index: usize,
        prod: &ServerShopProduct,
        is_creator_preview: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let clicked = prod.clone();
        let clicked_more = prod.clone();
        let clicked_cta = prod.clone();
        let aria = server_shop_product_card_aria(&prod.name);
        let price_display = server_shop_product_price_display(&prod.price);
        let product_kind = if prod.is_bundle {
            dc_intl::t("ih4QMU")
        } else if !prod.attachments.is_empty() {
            dc_intl::t("DWYJua")
        } else {
            dc_intl::t("o9xphc")
        };
        let (cta_label, cta_icon, cta_primary, cta_disabled) = if is_creator_preview {
            (dc_intl::t("xUi3BL"), None, true, true)
        } else if !prod.has_entitlement {
            (dc_intl::t("xUi3BL"), None, true, false)
        } else if prod.attachments.len() == 1 {
            (
                dc_intl::t("t9bE9b"),
                Some("plugin_cloud_download"),
                true,
                false,
            )
        } else if prod.attachments.len() > 1 {
            (dc_intl::t("UyuiUE"), Some("shop_arrow_right"), true, false)
        } else {
            (dc_intl::t("RcTOGF"), None, false, true)
        };
        let cover_img = prod
            .image_url
            .as_deref()
            .and_then(|u| self.images.get(u).cloned());

        let thumb = div()
            .relative()
            .w_full()
            .h(px(187.))
            .bg(rgba(0x2b2c31ff))
            .overflow_hidden()
            .flex()
            .items_center()
            .justify_center()
            .child(match cover_img {
                Some(image) => gpui::img(image)
                    .w_full()
                    .h_full()
                    .object_fit(gpui::ObjectFit::Cover)
                    .into_any_element(),
                None => icon(
                    "storefront_store",
                    40.,
                    "--control-primary-background-default",
                )
                .into_any_element(),
            })
            .when(prod.show_unlock_badge && !prod.has_entitlement, |box_el| {
                box_el.child(
                    div()
                        .absolute()
                        .inset_0()
                        .bg(rgba(0x00000066))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            div()
                                .px(px(10.))
                                .py(px(6.))
                                .rounded(px(999.))
                                .bg(rgba(0x000000b3))
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .child(icon("access_lock", 13., "--white"))
                                .child(
                                    div()
                                        .text_size(px(12.))
                                        .font_weight(FontWeight(600.))
                                        .text_color(color("--white"))
                                        .child(dc_intl::t("YmIiSe")),
                                ),
                        ),
                )
            })
            .when(prod.is_draft, |box_el| {
                box_el.child(
                    div()
                        .absolute()
                        .right(px(8.))
                        .bottom(px(8.))
                        .child(creator_draft_badge()),
                )
            });

        let role_row = prod.role.as_ref().map(|(role_name, role_rgb)| {
            let dot_rgba = ((*role_rgb) << 8) | 0xff;
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .child(
                    div()
                        .text_size(px(12.))
                        .font_weight(FontWeight(600.))
                        .text_color(color("--text-muted"))
                        .child(dc_intl::t("RnyseL")),
                )
                .child(
                    div()
                        .px(px(7.))
                        .py(px(2.))
                        .rounded(px(4.))
                        .bg(color("--background-surface-high"))
                        .border_1()
                        .border_color(color("--border-subtle"))
                        .flex()
                        .items_center()
                        .gap(px(5.))
                        .child(div().size(px(8.)).rounded_full().bg(rgba(dot_rgba)))
                        .child(
                            div()
                                .text_size(px(12.))
                                .font_weight(FontWeight(500.))
                                .text_color(color("--text-default"))
                                .truncate()
                                .child(role_name.clone()),
                        ),
                )
        });

        div()
            .id(SharedString::from(format!(
                "srv-shop-prod-{index}-{}",
                prod.id
            )))
            .aria_label(aria)
            .flex_1()
            .min_w_0()
            .rounded(px(10.))
            .border_1()
            .border_color(color("--border-subtle"))
            .hover(|s| s.border_color(color("--border-normal")))
            .bg(color("--background-base-lower"))
            .overflow_hidden()
            .cursor_pointer()
            .flex()
            .flex_col()
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some(m) = this.server_shop_modal.as_mut() {
                    if !clicked.published {
                        m.unavailable_alert = true;
                    } else {
                        m.detail = Some(ServerProductInfoModal {
                            product: clicked.clone(),
                            contents_expanded: false,
                        });
                    }
                }
                cx.notify();
            }))
            .child(thumb)
            .child(
                div()
                    .flex_1()
                    .p(px(14.))
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(
                        div()
                            .text_size(px(16.))
                            .line_height(px(20.))
                            .font_weight(FontWeight(600.))
                            .text_color(color("--text-strong"))
                            .truncate()
                            .child(prod.name.clone()),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .line_height(px(18.))
                                    .text_color(color("--text-muted"))
                                    .truncate()
                                    .child(prod.description.clone()),
                            )
                            .child(
                                div()
                                    .id(SharedString::from(format!(
                                        "srv-shop-prod-more-{index}-{}",
                                        prod.id
                                    )))
                                    .self_start()
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .gap(px(4.))
                                    .text_size(px(12.))
                                    .font_weight(FontWeight(600.))
                                    .text_color(color("--text-link"))
                                    .hover(|s| s.underline())
                                    .child(dc_intl::t("5fmYjW"))
                                    .child(icon("shop_arrow_right", 12., "--text-link"))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        if let Some(m) = this.server_shop_modal.as_mut() {
                                            m.detail = Some(ServerProductInfoModal {
                                                product: clicked_more.clone(),
                                                contents_expanded: false,
                                            });
                                        }
                                        cx.notify();
                                    })),
                            ),
                    )
                    .children(role_row)
                    .child(
                        div()
                            .mt_auto()
                            .pt(px(8.))
                            .border_t_1()
                            .border_color(color("--border-subtle"))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(8.))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(1.))
                                    .child(
                                        div()
                                            .text_size(px(15.))
                                            .font_weight(FontWeight(700.))
                                            .text_color(color("--interactive-text-active"))
                                            .child(price_display),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.))
                                            .text_color(color("--text-muted"))
                                            .child(product_kind),
                                    ),
                            )
                            .child(
                                div()
                                    .id(SharedString::from(format!(
                                        "srv-shop-prod-cta-{index}-{}",
                                        prod.id
                                    )))
                                    .h(px(32.))
                                    .px(px(12.))
                                    .rounded(px(6.))
                                    .bg(if cta_primary {
                                        color("--control-primary-background-default")
                                    } else {
                                        color("--control-secondary-background-default")
                                    })
                                    .when(cta_disabled, |b| b.opacity(0.55))
                                    .when(!cta_disabled, |b| {
                                        b.cursor_pointer().hover(|s| {
                                            s.bg(if cta_primary {
                                                color("--control-primary-background-hover")
                                            } else {
                                                color("--control-secondary-background-hover")
                                            })
                                        })
                                    })
                                    .flex()
                                    .items_center()
                                    .gap(px(5.))
                                    .text_size(px(13.))
                                    .font_weight(FontWeight(600.))
                                    .text_color(if cta_primary {
                                        color("--white")
                                    } else {
                                        color("--text-strong")
                                    })
                                    .children(cta_icon.map(|g| icon(g, 13., "--white")))
                                    .child(cta_label)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        if !cta_disabled {
                                            if let Some(m) = this.server_shop_modal.as_mut() {
                                                m.detail = Some(ServerProductInfoModal {
                                                    product: clicked_cta.clone(),
                                                    contents_expanded: clicked_cta.has_entitlement,
                                                });
                                            }
                                            cx.notify();
                                        }
                                    })),
                            ),
                    ),
            )
            .into_any_element()
    }

    pub(crate) fn close_server_shop(&mut self) -> bool {
        if let Some(m) = self.server_shop_modal.as_mut() {
            if m.description_modal_open {
                m.description_modal_open = false;
                return true;
            }
            if m.unavailable_alert {
                m.unavailable_alert = false;
                return true;
            }
            if m.report.take().is_some() {
                return true;
            }
            if m.detail.take().is_some() {
                return true;
            }
        }
        self.server_shop_modal.take().is_some()
    }

    /// Module 13197 (`ServerShopDescriptionModal`, CSS `78311`):
    /// modal displaying the full Server Shop description (`xPum5Q`, `aria-label: D98gRz`, `wdo1oB` "Sounds good").
    fn server_shop_description_dialog(
        &self,
        description: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let dialog = div()
            .id("server-shop-description-modal")
            .occlude()
            .w(px(460.))
            .rounded(px(12.))
            .border_1()
            .border_color(color("--border-subtle"))
            .bg(color("--background-surface-high"))
            .p(px(24.))
            .flex()
            .flex_col()
            .gap(px(12.))
            .aria_label(SharedString::from(dc_intl::t("D98gRz")))
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.))
                    .child(
                        div()
                            .text_size(px(20.))
                            .line_height(px(26.))
                            .font_weight(FontWeight(700.))
                            .text_color(color("--text-strong"))
                            .child(dc_intl::t("xPum5Q")),
                    )
                    .child(
                        div()
                            .id("server-shop-description-close")
                            .size(px(28.))
                            .rounded(px(6.))
                            .cursor_pointer()
                            .hover(|s| s.bg(color("--background-mod-subtle")))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icon("modal_close", 16., "--icon-subtle"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(m) = this.server_shop_modal.as_mut() {
                                    m.description_modal_open = false;
                                }
                                cx.notify();
                            })),
                    ),
            )
            .child(
                div()
                    .text_size(px(16.))
                    .line_height(px(22.))
                    .text_color(color("--text-muted"))
                    .child(description.to_owned()),
            )
            .child(
                div()
                    .id("server-shop-description-ok")
                    .mt(px(8.))
                    .w_full()
                    .h(px(38.))
                    .rounded(px(8.))
                    .bg(color("--control-primary-background-default"))
                    .hover(|s| s.bg(color("--control-primary-background-hover")))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(14.))
                    .font_weight(FontWeight(600.))
                    .text_color(color("--white"))
                    .child(dc_intl::t("wdo1oB"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(m) = this.server_shop_modal.as_mut() {
                            m.description_modal_open = false;
                        }
                        cx.notify();
                    })),
            );
        deferred(
            div()
                .id("server-shop-description-backdrop")
                .occlude()
                .absolute()
                .inset_0()
                .bg(rgba(0x000000b3))
                .flex()
                .items_center()
                .justify_center()
                .on_click(cx.listener(|this, _, _, cx| {
                    if let Some(m) = this.server_shop_modal.as_mut() {
                        m.description_modal_open = false;
                    }
                    cx.notify();
                }))
                .child(dialog),
        )
        .with_priority(5)
        .into_any_element()
    }

    /// Module 558067: `"This product is not available."` (`wLrh03`, `DW9yJj`, `BddRzS`, `size: "sm"` 400px).
    fn server_shop_unavailable_dialog(&self, cx: &mut Context<Self>) -> AnyElement {
        let dialog = div()
            .id("server-shop-unavailable-modal")
            .occlude()
            .w(px(400.))
            .rounded(px(12.))
            .border_1()
            .border_color(color("--border-subtle"))
            .bg(color("--background-surface-high"))
            .p(px(24.))
            .flex()
            .flex_col()
            .gap(px(12.))
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .text_size(px(20.))
                    .line_height(px(24.))
                    .font_weight(FontWeight(700.))
                    .text_color(color("--text-strong"))
                    .child(dc_intl::t("wLrh03")),
            )
            .child(
                div()
                    .text_size(px(14.))
                    .line_height(px(20.))
                    .text_color(color("--text-default"))
                    .child(dc_intl::t("DW9yJj")),
            )
            .child(
                div()
                    .id("server-shop-unavailable-ok")
                    .mt(px(8.))
                    .w_full()
                    .h(px(38.))
                    .rounded(px(8.))
                    .bg(color("--control-primary-background-default"))
                    .hover(|s| s.bg(color("--control-primary-background-hover")))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(14.))
                    .font_weight(FontWeight(600.))
                    .text_color(color("--white"))
                    .child(dc_intl::t("BddRzS"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(m) = this.server_shop_modal.as_mut() {
                            m.unavailable_alert = false;
                        }
                        cx.notify();
                    })),
            );
        deferred(
            div()
                .id("server-shop-unavailable-backdrop")
                .occlude()
                .absolute()
                .inset_0()
                .bg(rgba(0x000000b3))
                .flex()
                .items_center()
                .justify_center()
                .on_click(cx.listener(|this, _, _, cx| {
                    if let Some(m) = this.server_shop_modal.as_mut() {
                        m.unavailable_alert = false;
                    }
                    cx.notify();
                }))
                .child(dialog),
        )
        .with_priority(5)
        .into_any_element()
    }

    pub(in crate::ui) fn server_shop_modal_layer(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let modal = self.server_shop_modal.as_ref()?;
        if modal.description_modal_open {
            let desc = modal.description.as_deref().unwrap_or("");
            return Some(self.server_shop_description_dialog(desc, cx));
        }
        if modal.unavailable_alert {
            return Some(self.server_shop_unavailable_dialog(cx));
        }
        if let Some(report) = modal.report.as_ref() {
            return Some(self.server_shop_report_dialog(report, cx));
        }
        if let Some(detail) = modal.detail.as_ref() {
            return Some(self.server_product_info_dialog(
                &modal.guild_name,
                modal.is_creator_preview,
                detail,
                cx,
            ));
        }
        let tab = modal.tab;
        let welcome_header = self.server_shop_welcome_header(modal, cx);

        let tab_btn = |id: &'static str,
                       title_key: &'static str,
                       sub_key: &'static str,
                       which: ServerShopTab,
                       cx: &mut Context<Self>| {
            let active = tab == which;
            div()
                .id(id)
                .flex_1()
                .p(px(12.))
                .rounded(px(8.))
                .border_1()
                .border_color(if active {
                    color("--control-primary-background-default")
                } else {
                    color("--border-subtle")
                })
                .bg(if active {
                    color("--background-mod-subtle")
                } else {
                    color("--background-base-lower")
                })
                .cursor_pointer()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(
                    div()
                        .text_size(px(14.))
                        .font_weight(FontWeight(600.))
                        .text_color(color("--text-strong"))
                        .child(dc_intl::t(title_key)),
                )
                .child(
                    div()
                        .text_size(px(12.))
                        .line_height(px(16.))
                        .text_color(color("--text-muted"))
                        .child(dc_intl::t(sub_key)),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(m) = this.server_shop_modal.as_mut() {
                        m.tab = which;
                    }
                    cx.notify();
                }))
        };

        let preview_banner = modal.is_creator_preview.then(|| {
            let msg = if modal.is_tab_layout {
                dc_intl::t("F4Z0nV")
            } else {
                dc_intl::t("pzTFpM")
            };
            let btn = if modal.is_tab_layout {
                dc_intl::t("YF35pV")
            } else {
                dc_intl::t("r30bky")
            };
            div()
                .px(px(16.))
                .py(px(10.))
                .bg(color("--background-base-lower"))
                .border_b_1()
                .border_color(color("--border-subtle"))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.))
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(color("--text-default"))
                        .child(msg),
                )
                .child(
                    div()
                        .id("server-shop-remove-preview")
                        .px(px(10.))
                        .py(px(4.))
                        .rounded(px(6.))
                        .bg(color("--control-secondary-background-default"))
                        .hover(|s| s.bg(color("--control-secondary-background-hover")))
                        .cursor_pointer()
                        .text_size(px(12.))
                        .font_weight(FontWeight(500.))
                        .text_color(color("--text-strong"))
                        .child(btn)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.close_server_shop();
                            cx.notify();
                        })),
                )
        });

        let content: AnyElement = match tab {
            ServerShopTab::Products => {
                if modal.products.is_empty() {
                    div()
                        .p(px(28.))
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(10.))
                        .child(
                            div()
                                .text_size(px(18.))
                                .font_weight(FontWeight(700.))
                                .text_color(color("--text-strong"))
                                .child(dc_intl::t("U2hvDo")),
                        )
                        .child(
                            div()
                                .text_size(px(14.))
                                .line_height(px(20.))
                                .text_color(color("--text-default"))
                                .text_center()
                                .child(dc_intl::t("w/TNGT")),
                        )
                        .into_any_element()
                } else {
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(12.))
                        .when(!modal.promo_dismissed, |col| {
                            col.child(
                                div()
                                    .p(px(12.))
                                    .rounded(px(8.))
                                    .bg(color("--background-base-lower"))
                                    .border_1()
                                    .border_color(color("--border-subtle"))
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(12.))
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap(px(2.))
                                            .child(
                                                div()
                                                    .text_size(px(13.))
                                                    .font_weight(FontWeight(600.))
                                                    .text_color(color("--text-strong"))
                                                    .child(dc_intl::t("827i8I")),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(12.))
                                                    .text_color(color("--text-muted"))
                                                    .child(dc_intl::t("GF433I")),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .id("server-shop-dismiss-promo")
                                            .px(px(10.))
                                            .py(px(5.))
                                            .rounded(px(6.))
                                            .bg(color("--control-secondary-background-default"))
                                            .cursor_pointer()
                                            .text_size(px(12.))
                                            .text_color(color("--text-strong"))
                                            .child(dc_intl::t("WAI6xu"))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                if let Some(m) = this.server_shop_modal.as_mut() {
                                                    m.promo_dismissed = true;
                                                }
                                                cx.notify();
                                            })),
                                    ),
                            )
                        })
                        .child(
                            // Header row + Module 324269 Server Shop Listings Sort Menu (`4jfWTK`, `mBvLev`, `3b//lO`)
                            div()
                                .relative()
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(
                                    div()
                                        .text_size(px(12.))
                                        .font_weight(FontWeight(700.))
                                        .text_color(color("--text-muted"))
                                        .child(dc_intl::t("qe4kTa").to_uppercase()),
                                )
                                .child(
                                    div()
                                        .id("server-shop-sort-btn")
                                        .aria_label(SharedString::from(dc_intl::t("4jfWTK")))
                                        .h(px(30.))
                                        .px(px(10.))
                                        .rounded(px(6.))
                                        .border_1()
                                        .border_color(color("--border-muted"))
                                        .bg(color("--control-secondary-background-default"))
                                        .hover(|s| {
                                            s.bg(color("--control-secondary-background-hover"))
                                        })
                                        .cursor_pointer()
                                        .flex()
                                        .items_center()
                                        .gap(px(6.))
                                        .text_size(px(12.))
                                        .font_weight(FontWeight(600.))
                                        .text_color(color("--control-secondary-text-default"))
                                        .child(modal.sort_option.label())
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            if let Some(m) = this.server_shop_modal.as_mut() {
                                                m.sort_menu_open = !m.sort_menu_open;
                                            }
                                            cx.notify();
                                        })),
                                )
                                .when(modal.sort_menu_open, |row| {
                                    let current = modal.sort_option;
                                    row.child(
                                        deferred(
                                            div()
                                                .id("server-shop-sort-menu")
                                                .aria_label(SharedString::from(dc_intl::t(
                                                    "4jfWTK",
                                                )))
                                                .occlude()
                                                .absolute()
                                                .bottom(px(36.))
                                                .right(px(0.))
                                                .w(px(220.))
                                                .p(px(8.))
                                                .rounded(px(8.))
                                                .border_1()
                                                .border_color(color("--border-subtle"))
                                                .bg(color("--background-surface-higher"))
                                                .shadow_xl()
                                                .flex()
                                                .flex_col()
                                                .gap(px(2.))
                                                .child(
                                                    div()
                                                        .px(px(8.))
                                                        .py(px(4.))
                                                        .text_size(px(11.))
                                                        .font_weight(FontWeight(700.))
                                                        .text_color(color("--text-muted"))
                                                        .child(dc_intl::t("mBvLev").to_uppercase()),
                                                )
                                                .children(
                                                    ServerShopSort::MENU_ORDER.into_iter().map(
                                                        |opt| {
                                                            let checked = opt == current;
                                                            div()
                                                                .id(SharedString::from(format!(
                                                                    "server-shop-sort-{}",
                                                                    opt as u8
                                                                )))
                                                                .px(px(8.))
                                                                .py(px(6.))
                                                                .rounded(px(4.))
                                                                .cursor_pointer()
                                                                .hover(|s| {
                                                                    s.bg(color(
                                                                        "--background-mod-subtle",
                                                                    ))
                                                                })
                                                                .flex()
                                                                .items_center()
                                                                .justify_between()
                                                                .text_size(px(13.))
                                                                .font_weight(FontWeight(
                                                                    if checked {
                                                                        600.
                                                                    } else {
                                                                        400.
                                                                    },
                                                                ))
                                                                .text_color(color("--text-strong"))
                                                                .child(opt.label())
                                                                .when(checked, |d| {
                                                                    d.child(icon(
                                                                        "checkmark_large",
                                                                        14.,
                                                                        "--brand-500",
                                                                    ))
                                                                })
                                                                .on_click(cx.listener(
                                                                    move |this, _, _, cx| {
                                                                        if let Some(m) = this
                                                                            .server_shop_modal
                                                                            .as_mut()
                                                                        {
                                                                            m.sort_option = opt;
                                                                            m.sort_menu_open =
                                                                                false;
                                                                        }
                                                                        cx.notify();
                                                                    },
                                                                ))
                                                        },
                                                    ),
                                                )
                                                .child(
                                                    div()
                                                        .my(px(4.))
                                                        .h(px(1.))
                                                        .w_full()
                                                        .bg(color("--border-subtle")),
                                                )
                                                .child(
                                                    div()
                                                        .id("server-shop-sort-reset")
                                                        .px(px(8.))
                                                        .py(px(6.))
                                                        .rounded(px(4.))
                                                        .cursor_pointer()
                                                        .hover(|s| {
                                                            s.bg(color("--background-mod-subtle"))
                                                        })
                                                        .text_size(px(13.))
                                                        .text_color(color("--text-muted"))
                                                        .child(dc_intl::t("3b//lO"))
                                                        .on_click(cx.listener(|this, _, _, cx| {
                                                            if let Some(m) =
                                                                this.server_shop_modal.as_mut()
                                                            {
                                                                m.sort_option =
                                                                    m.default_sort_option;
                                                                m.sort_menu_open = false;
                                                            }
                                                            cx.notify();
                                                        })),
                                                ),
                                        )
                                        .with_priority(9),
                                    )
                                }),
                        )
                        .child(
                            div().flex().gap(px(12.)).children(
                                sorted_server_shop_indices(&modal.products, modal.sort_option)
                                    .into_iter()
                                    .map(|i| {
                                        let prod = &modal.products[i];
                                        self.server_shop_product_card(
                                            i,
                                            prod,
                                            modal.is_creator_preview,
                                            cx,
                                        )
                                    }),
                            ),
                        )
                        .into_any_element()
                }
            }
            ServerShopTab::Subscriptions => {
                let notice = dc_intl::format("ycs4oO", &[]);
                div()
                    .p(px(20.))
                    .rounded(px(10.))
                    .border_1()
                    .border_color(color("--border-subtle"))
                    .bg(color("--background-base-lower"))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(10.))
                    .child(icon(
                        "boost_gem",
                        32.,
                        "--control-primary-background-default",
                    ))
                    .child(
                        div()
                            .text_size(px(15.))
                            .font_weight(FontWeight(600.))
                            .text_color(color("--text-strong"))
                            .child(dc_intl::t("KzCF/6")),
                    )
                    .child(
                        div()
                            .text_size(px(13.))
                            .text_color(color("--text-muted"))
                            .child(notice),
                    )
                    .into_any_element()
            }
        };

        let learn_more = dc_intl::format("umfZ8q", &[]);

        let dialog = div()
            .id("server-shop-modal")
            .occlude()
            .w(px(660.))
            .max_h(px(660.))
            .rounded(px(12.))
            .border_1()
            .border_color(color("--border-subtle"))
            .bg(color("--background-surface-high"))
            .overflow_hidden()
            .shadow(vec![gpui::BoxShadow {
                color: gpui::hsla(0., 0., 0., 0.3),
                offset: gpui::point(px(0.), px(12.)),
                blur_radius: px(28.),
                spread_radius: px(0.),
                inset: false,
            }])
            .flex()
            .flex_col()
            .children(preview_banner)
            .child(
                div()
                    .flex_none()
                    .px(px(20.))
                    .py(px(14.))
                    .border_b_1()
                    .border_color(color("--border-subtle"))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                div()
                                    .text_size(px(19.))
                                    .font_weight(FontWeight(700.))
                                    .text_color(color("--text-strong"))
                                    .child(dc_intl::t("al5EXL")),
                            )
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .text_color(color("--text-muted"))
                                    .child(format!("· {}", modal.guild_name)),
                            ),
                    )
                    .child(
                        div()
                            .id("server-shop-close")
                            .size(px(30.))
                            .rounded(px(8.))
                            .cursor_pointer()
                            .hover(|s| s.bg(color("--background-mod-subtle")))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icon("modal_close", 18., "--interactive-icon-default"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.close_server_shop();
                                cx.notify();
                            })),
                    ),
            )
            .child(
                div()
                    .id("server-shop-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(px(20.))
                    .py(px(14.))
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .child(welcome_header)
                    .child(
                        div()
                            .flex()
                            .gap(px(12.))
                            .child(tab_btn(
                                "server-shop-tab-products",
                                "odvTUp",
                                "0JFpRW",
                                ServerShopTab::Products,
                                cx,
                            ))
                            .child(tab_btn(
                                "server-shop-tab-subs",
                                "KzCF/6",
                                "jqz+ly",
                                ServerShopTab::Subscriptions,
                                cx,
                            )),
                    )
                    .child(content)
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(color("--text-muted"))
                            .child(learn_more),
                    ),
            );

        Some(
            deferred(
                div()
                    .id("server-shop-backdrop")
                    .occlude()
                    .absolute()
                    .inset_0()
                    .bg(rgba(0x000000b8))
                    .flex()
                    .items_center()
                    .justify_center()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.close_server_shop();
                        cx.notify();
                    }))
                    .child(dialog),
            )
            .with_priority(3)
            .into_any_element(),
        )
    }

    /// Renders `GUILD_PRODUCT_LISTING_INFO_MODAL` (module 733230 + 571654 + 411342 + 731423 + 179499):
    /// subtitle `xImSei` (`"{productType} offered by {personName}"`), cover hero, expandable
    /// `ESEKua`/`DKNxgB` ("View/Collapse Product Contents") showing `DWYJua` Downloadable attachments
    /// and `o9xphc` Role pill (with lock icon when unentitled), `TNnDJs` "Product Details" description,
    /// and action bar with price + Purchase/Purchased/Download Now/Access Files button.
    fn server_product_info_dialog(
        &self,
        guild_name: &str,
        is_creator_preview: bool,
        detail: &ServerProductInfoModal,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let product = &detail.product;
        let has_att = !product.attachments.is_empty();
        let has_role = product.role.is_some();
        let product_type = match (has_att, has_role) {
            (true, true) => dc_intl::t("ih4QMU"),
            (true, false) => dc_intl::t("DWYJua"),
            _ => dc_intl::t("o9xphc"),
        };
        let subtitle = dc_intl::format(
            "xImSei",
            &[
                ("productType", product_type.into()),
                ("personName", guild_name.into()),
            ],
        );
        let role_pill = product.role.as_ref().map(|(rname, rcol)| {
            let dot_rgba = ((*rcol) << 8) | 0xff;
            let _sr_prefix = dc_intl::t("RnyseL");
            div()
                .self_start()
                .px(px(10.))
                .py(px(5.))
                .rounded(px(6.))
                .bg(color("--background-mod-subtle"))
                .border_1()
                .border_color(color("--border-subtle"))
                .flex()
                .items_center()
                .gap(px(6.))
                .child(div().size(px(10.)).rounded_full().bg(rgba(dot_rgba)))
                .child(
                    div()
                        .text_size(px(13.))
                        .font_weight(FontWeight(500.))
                        .text_color(color("--text-strong"))
                        .child(rname.clone()),
                )
                .when(!product.has_entitlement, |pill| {
                    pill.child(icon("access_lock", 12., "--text-muted"))
                })
                .into_any_element()
        });

        let contents_section: Option<AnyElement> = if has_att {
            let expanded = detail.contents_expanded;
            let toggle_label = if expanded {
                dc_intl::t("DKNxgB")
            } else {
                dc_intl::t("ESEKua")
            };
            let att_rows: Vec<AnyElement> = product
                .attachments
                .iter()
                .map(|(aid, fname, bytes)| {
                    let mb = (*bytes as f64) / (1024. * 1024.);
                    div()
                        .id(SharedString::from(format!("srv-prod-att-{aid}")))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .text_size(px(13.))
                        .text_color(color("--text-default"))
                        .child(icon("plugin_cloud_download", 14., "--text-muted"))
                        .child(fname.clone())
                        .child(
                            div()
                                .text_color(color("--text-muted"))
                                .child(format!("• {mb:.2} MB")),
                        )
                        .into_any_element()
                })
                .collect();
            Some(
                div()
                    .p(px(12.))
                    .rounded(px(8.))
                    .bg(color("--background-base-lower"))
                    .border_1()
                    .border_color(color("--border-subtle"))
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .child(
                        div()
                            .id("srv-prod-contents-toggle")
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .justify_between()
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(d) = this
                                    .server_shop_modal
                                    .as_mut()
                                    .and_then(|m| m.detail.as_mut())
                                {
                                    d.contents_expanded = !d.contents_expanded;
                                }
                                cx.notify();
                            }))
                            .child(
                                div()
                                    .text_size(px(14.))
                                    .font_weight(FontWeight(600.))
                                    .text_color(color("--text-strong"))
                                    .child(toggle_label),
                            )
                            .child(icon("shop_select_chevron", 14., "--text-muted")),
                    )
                    .when(expanded, |box_col| {
                        box_col
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(6.))
                                    .child(
                                        div()
                                            .text_size(px(11.))
                                            .font_weight(FontWeight(700.))
                                            .text_color(color("--text-muted"))
                                            .child(dc_intl::t("DWYJua").to_uppercase()),
                                    )
                                    .children(att_rows),
                            )
                            .when_some(role_pill, |col, pill| {
                                col.child(div().w_full().h(px(1.)).bg(color("--border-subtle")))
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap(px(6.))
                                            .child(
                                                div()
                                                    .text_size(px(11.))
                                                    .font_weight(FontWeight(700.))
                                                    .text_color(color("--text-muted"))
                                                    .child(dc_intl::t("o9xphc").to_uppercase()),
                                            )
                                            .child(pill),
                                    )
                            })
                    })
                    .into_any_element(),
            )
        } else {
            role_pill
        };

        let (cta_label, cta_icon, cta_primary, cta_disabled) = if is_creator_preview {
            (dc_intl::t("xUi3BL"), None, true, true)
        } else if !product.has_entitlement {
            (dc_intl::t("xUi3BL"), None, true, false)
        } else if product.attachments.len() == 1 {
            (
                dc_intl::t("t9bE9b"),
                Some("plugin_cloud_download"),
                true,
                false,
            )
        } else if product.attachments.len() > 1 {
            (dc_intl::t("UyuiUE"), Some("shop_arrow_right"), true, false)
        } else {
            (dc_intl::t("RcTOGF"), None, false, true)
        };

        let dialog = div()
            .id("server-product-info-modal")
            .occlude()
            .w(px(480.))
            .rounded(px(12.))
            .bg(color("--modal-background"))
            .border_1()
            .border_color(color("--border-subtle"))
            .overflow_hidden()
            .flex()
            .flex_col()
            .on_click(cx.listener(|_, _, _, cx| cx.stop_propagation()))
            // Header
            .child(
                div()
                    .px(px(20.))
                    .pt(px(18.))
                    .pb(px(12.))
                    .flex()
                    .items_start()
                    .justify_between()
                    .gap(px(12.))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(
                                div()
                                    .text_size(px(20.))
                                    .line_height(px(24.))
                                    .font_weight(FontWeight(700.))
                                    .text_color(color("--text-strong"))
                                    .child(product.name.clone()),
                            )
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .line_height(px(18.))
                                    .text_color(color("--text-muted"))
                                    .child(subtitle),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .child({
                                let report_name = product.name.clone();
                                div()
                                    .id("srv-prod-info-report")
                                    .h(px(28.))
                                    .px(px(8.))
                                    .rounded(px(6.))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(color("--background-mod-subtle")))
                                    .flex()
                                    .items_center()
                                    .text_size(px(12.))
                                    .font_weight(FontWeight(500.))
                                    .text_color(color("--text-muted"))
                                    .child(dc_intl::t("+78Pfm"))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        if let Some(m) = this.server_shop_modal.as_mut() {
                                            m.report = Some(ServerShopReportModal {
                                                sku_name: report_name.clone(),
                                                submitted: false,
                                            });
                                        }
                                        cx.notify();
                                    }))
                            })
                            .child(
                                div()
                                    .id("srv-prod-info-close")
                                    .size(px(28.))
                                    .rounded(px(6.))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(color("--background-mod-subtle")))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(icon("modal_close", 16., "--interactive-icon-default"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if let Some(m) = this.server_shop_modal.as_mut() {
                                            m.detail = None;
                                        }
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
            // Body
            .child(
                div()
                    .px(px(20.))
                    .pb(px(16.))
                    .flex()
                    .flex_col()
                    .gap(px(14.))
                    // Cover visual placeholder
                    .child(
                        div()
                            .w_full()
                            .h(px(148.))
                            .rounded(px(8.))
                            .bg(color("--background-base-lower"))
                            .border_1()
                            .border_color(color("--border-subtle"))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icon(
                                "storefront_store",
                                40.,
                                "--control-primary-background-default",
                            )),
                    )
                    .children(contents_section)
                    .child(div().w_full().h(px(1.)).bg(color("--border-subtle")))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(6.))
                            .child(
                                div()
                                    .text_size(px(16.))
                                    .font_weight(FontWeight(600.))
                                    .text_color(color("--text-strong"))
                                    .child(dc_intl::t("TNnDJs")),
                            )
                            .child(
                                div()
                                    .text_size(px(14.))
                                    .line_height(px(20.))
                                    .text_color(color("--text-muted"))
                                    .child(product.description.clone()),
                            ),
                    ),
            )
            // Action bar
            .child(
                div()
                    .px(px(20.))
                    .py(px(14.))
                    .bg(color("--modal-footer-background"))
                    .border_t_1()
                    .border_color(color("--border-subtle"))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(20.))
                            .font_weight(FontWeight(700.))
                            .text_color(color("--text-strong"))
                            .child(product.price.clone()),
                    )
                    .child(
                        div()
                            .id("srv-prod-info-cta")
                            .h(px(38.))
                            .px(px(18.))
                            .rounded(px(8.))
                            .bg(if cta_primary {
                                color("--control-primary-background-default")
                            } else {
                                color("--control-secondary-background-default")
                            })
                            .when(cta_disabled, |btn| btn.opacity(0.55))
                            .when(!cta_disabled, |btn| {
                                btn.cursor_pointer().hover(|s| {
                                    s.bg(if cta_primary {
                                        color("--control-primary-background-hover")
                                    } else {
                                        color("--control-secondary-background-hover")
                                    })
                                })
                            })
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .text_size(px(14.))
                            .font_weight(FontWeight(600.))
                            .text_color(if cta_primary {
                                color("--white")
                            } else {
                                color("--text-strong")
                            })
                            .children(cta_icon.map(|g| icon(g, 15., "--white")))
                            .child(cta_label)
                            .when(!cta_disabled, |btn| {
                                btn.on_click(cx.listener(|this, _, _, cx| {
                                    if let Some(m) = this.server_shop_modal.as_mut() {
                                        m.detail = None;
                                    }
                                    cx.notify();
                                }))
                            }),
                    ),
            );

        deferred(
            div()
                .id("server-product-info-backdrop")
                .occlude()
                .absolute()
                .inset_0()
                .bg(rgba(0x000000b3))
                .flex()
                .items_center()
                .justify_center()
                .on_click(cx.listener(|this, _, _, cx| {
                    if let Some(m) = this.server_shop_modal.as_mut() {
                        m.detail = None;
                    }
                    cx.notify();
                }))
                .child(dialog),
        )
        .with_priority(3)
        .into_any_element()
    }

    /// Renders the Report a Server Shop Listing SKU dialog (module 200073: `avKMZo`, `+78Pfm`,
    /// `ETE/oC`, `jkvpmk` with Server Monetization Terms & Community Guidelines links, and post-submit
    /// `sUvCKU` / `7KJnk0` confirmation).
    fn server_shop_report_dialog(
        &self,
        report: &ServerShopReportModal,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        const MONETIZATION_TERMS: &str =
            "https://support.discord.com/hc/en-us/articles/5330075836311";
        const COMMUNITY_GUIDELINES: &str = "https://discord.com/guidelines";
        let title = if report.submitted {
            dc_intl::t("sUvCKU").to_owned()
        } else {
            dc_intl::format(
                "avKMZo",
                &[("listingName", report.sku_name.as_str().into())],
            )
        };
        let body_text = if report.submitted {
            dc_intl::format("7KJnk0", &[("skuName", report.sku_name.as_str().into())])
        } else {
            dc_intl::format_runs(
                "jkvpmk",
                &[
                    ("listingName", report.sku_name.as_str().into()),
                    ("monetizationTermsUrl", MONETIZATION_TERMS.into()),
                    ("communityGuidelinesUrl", COMMUNITY_GUIDELINES.into()),
                ],
            )
            .into_iter()
            .map(|(s, _)| s)
            .collect()
        };
        let dialog = div()
            .id("server-shop-report-modal")
            .occlude()
            .w(px(440.))
            .rounded(px(12.))
            .bg(color("--modal-background"))
            .border_1()
            .border_color(color("--border-subtle"))
            .overflow_hidden()
            .flex()
            .flex_col()
            .on_click(cx.listener(|_, _, _, cx| cx.stop_propagation()))
            .child(
                div()
                    .px(px(20.))
                    .pt(px(18.))
                    .pb(px(10.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(18.))
                            .font_weight(FontWeight(700.))
                            .text_color(color("--text-strong"))
                            .child(title),
                    )
                    .child(
                        div()
                            .id("srv-shop-report-close")
                            .size(px(28.))
                            .rounded(px(6.))
                            .cursor_pointer()
                            .hover(|s| s.bg(color("--background-mod-subtle")))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icon("modal_close", 16., "--interactive-icon-default"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(m) = this.server_shop_modal.as_mut() {
                                    m.report = None;
                                }
                                cx.notify();
                            })),
                    ),
            )
            .child(
                div()
                    .px(px(20.))
                    .pb(px(18.))
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .child(
                        div()
                            .text_size(px(14.))
                            .line_height(px(20.))
                            .text_color(color("--text-default"))
                            .child(body_text),
                    )
                    .when(!report.submitted, |col| {
                        col.child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(12.))
                                .child(
                                    div()
                                        .id("srv-shop-report-terms")
                                        .cursor_pointer()
                                        .text_size(px(13.))
                                        .text_color(color("--text-link"))
                                        .hover(|s| s.underline())
                                        .child("Server Monetization Terms")
                                        .on_click(cx.listener(|_, _, _, cx| {
                                            cx.open_url(MONETIZATION_TERMS);
                                        })),
                                )
                                .child(
                                    div()
                                        .id("srv-shop-report-guidelines")
                                        .cursor_pointer()
                                        .text_size(px(13.))
                                        .text_color(color("--text-link"))
                                        .hover(|s| s.underline())
                                        .child("Community Guidelines")
                                        .on_click(cx.listener(|_, _, _, cx| {
                                            cx.open_url(COMMUNITY_GUIDELINES);
                                        })),
                                ),
                        )
                    }),
            )
            .child(
                div()
                    .px(px(20.))
                    .py(px(14.))
                    .bg(color("--modal-footer-background"))
                    .border_t_1()
                    .border_color(color("--border-subtle"))
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(px(8.))
                    .when(!report.submitted, |bar| {
                        bar.child(
                            div()
                                .id("srv-shop-report-cancel")
                                .h(px(36.))
                                .px(px(16.))
                                .rounded(px(8.))
                                .bg(color("--control-secondary-background-default"))
                                .hover(|s| s.bg(color("--control-secondary-background-hover")))
                                .cursor_pointer()
                                .flex()
                                .items_center()
                                .text_size(px(14.))
                                .font_weight(FontWeight(500.))
                                .text_color(color("--text-strong"))
                                .child(dc_intl::t("ETE/oC"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if let Some(m) = this.server_shop_modal.as_mut() {
                                        m.report = None;
                                    }
                                    cx.notify();
                                })),
                        )
                        .child(
                            div()
                                .id("srv-shop-report-confirm")
                                .h(px(36.))
                                .px(px(16.))
                                .rounded(px(8.))
                                .bg(color("--status-danger"))
                                .hover(|s| s.opacity(0.9))
                                .cursor_pointer()
                                .flex()
                                .items_center()
                                .text_size(px(14.))
                                .font_weight(FontWeight(600.))
                                .text_color(color("--white"))
                                .child(dc_intl::t("+78Pfm"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if let Some(r) = this
                                        .server_shop_modal
                                        .as_mut()
                                        .and_then(|m| m.report.as_mut())
                                    {
                                        r.submitted = true;
                                    }
                                    cx.notify();
                                })),
                        )
                    })
                    .when(report.submitted, |bar| {
                        bar.child(
                            div()
                                .id("srv-shop-report-done")
                                .h(px(36.))
                                .px(px(18.))
                                .rounded(px(8.))
                                .bg(color("--control-primary-background-default"))
                                .hover(|s| s.bg(color("--control-primary-background-hover")))
                                .cursor_pointer()
                                .flex()
                                .items_center()
                                .text_size(px(14.))
                                .font_weight(FontWeight(600.))
                                .text_color(color("--white"))
                                .child(dc_intl::t("BddRzS"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if let Some(m) = this.server_shop_modal.as_mut() {
                                        m.report = None;
                                    }
                                    cx.notify();
                                })),
                        )
                    }),
            );
        deferred(
            div()
                .id("server-shop-report-backdrop")
                .occlude()
                .absolute()
                .inset_0()
                .bg(rgba(0x000000b3))
                .flex()
                .items_center()
                .justify_center()
                .on_click(cx.listener(|this, _, _, cx| {
                    if let Some(m) = this.server_shop_modal.as_mut() {
                        m.report = None;
                    }
                    cx.notify();
                }))
                .child(dialog),
        )
        .with_priority(4)
        .into_any_element()
    }

    #[cfg(feature = "capture")]
    pub(crate) fn script_server_shop(&mut self, arg: &str, cx: &mut Context<Self>) -> String {
        if arg.trim() == "close" {
            self.server_shop_modal = None;
            cx.notify();
            return "server-shop: closed".to_owned();
        }
        let sample_bundle = ServerShopProduct {
            id: "p1".to_owned(),
            name: "Starter Wallpaper Pack".to_owned(),
            price: "$3.99".to_owned(),
            is_bundle: true,
            description: "4K wallpapers plus an exclusive Patron role badge.".to_owned(),
            attachments: vec![
                (
                    "a1".to_owned(),
                    "desktop_4k_pack.zip".to_owned(),
                    14_800_000,
                ),
                (
                    "a2".to_owned(),
                    "mobile_wallpapers.zip".to_owned(),
                    6_250_000,
                ),
            ],
            role: Some(("Shop Patron".to_owned(), 0x5865f2)),
            has_entitlement: arg == "product-owned",
            image_url: None,
            is_draft: false,
            show_unlock_badge: true,
            published: true,
        };
        let products = if arg == "empty" {
            Vec::new()
        } else {
            vec![
                sample_bundle.clone(),
                ServerShopProduct {
                    id: "p2".to_owned(),
                    name: "VIP Color Role".to_owned(),
                    price: "$2.99".to_owned(),
                    is_bundle: false,
                    description: "Stand out in the member list with custom flair.".to_owned(),
                    attachments: Vec::new(),
                    role: Some(("VIP Color".to_owned(), 0xeb459e)),
                    has_entitlement: false,
                    image_url: None,
                    is_draft: arg == "draft",
                    show_unlock_badge: false,
                    published: arg != "draft",
                },
            ]
        };
        let detail = match arg {
            "product-info" => Some(ServerProductInfoModal {
                product: sample_bundle,
                contents_expanded: false,
            }),
            "product-info-expanded" | "product-owned" => Some(ServerProductInfoModal {
                product: sample_bundle,
                contents_expanded: true,
            }),
            _ => None,
        };
        let report = match arg {
            "report" => Some(ServerShopReportModal {
                sku_name: "Starter Wallpaper Pack".to_owned(),
                submitted: false,
            }),
            "report-submitted" => Some(ServerShopReportModal {
                sku_name: "Starter Wallpaper Pack".to_owned(),
                submitted: true,
            }),
            _ => None,
        };
        self.server_shop_modal = Some(ServerShopModal {
            guild_id: 0,
            guild_name: "cloudcord fixture".to_owned(),
            tab: if arg == "subs" {
                ServerShopTab::Subscriptions
            } else {
                ServerShopTab::Products
            },
            products,
            is_creator_preview: arg != "member"
                && arg != "draft"
                && detail.is_none()
                && report.is_none(),
            is_tab_layout: arg != "page",
            promo_dismissed: arg == "draft",
            detail,
            report,
            unavailable_alert: arg == "unavailable",
            description: Some(
                "Support the community with exclusive roles, downloadable packs, and custom perks."
                    .to_owned(),
            ),
            description_modal_open: arg == "description",
            sort_option: ServerShopSort::NewestArrivals,
            default_sort_option: ServerShopSort::NewestArrivals,
            sort_menu_open: arg == "sort",
        });
        cx.notify();
        format!("server-shop: {arg}")
    }
}

/// Server Shop Product Purchase Success modal (module 779457 + 179499 + 228105).
#[derive(Clone, Debug)]
#[allow(dead_code)]
pub(crate) struct ServerShopPurchaseSuccessModal {
    pub guild_id: u64,
    pub guild_name: String,
    pub product_id: String,
    pub product_name: String,
    pub product_type: String,
    pub total_paid: String,
    pub attachments: Vec<(String, String)>,
    pub role_name: Option<String>,
    pub loading: bool,
    pub error: bool,
}

impl Root {
    /// Renders module `779457` Server Shop Product Purchase Success modal.
    pub(in crate::ui) fn server_shop_purchase_success_layer(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let modal = self.server_shop_purchase_success.as_ref()?;
        let _extra_keys = (dc_intl::t("R0RpRX"), dc_intl::t("eAn6z2"));
        let card: AnyElement = if modal.error {
            // Product refresh failure alert (`OCwKlu` / `VQ0lXY` / `NX+WJN`)
            div()
                .id("server-shop-success-err")
                .w(px(420.))
                .rounded(px(12.))
                .bg(color("--background-surface-high"))
                .border_1()
                .border_color(color("--border-subtle"))
                .p(px(24.))
                .flex()
                .flex_col()
                .gap(px(12.))
                .on_click(|_, _, cx| cx.stop_propagation())
                .child(
                    div()
                        .text_size(px(18.))
                        .font_weight(FontWeight(700.))
                        .text_color(color("--text-strong"))
                        .child(dc_intl::t("OCwKlu")),
                )
                .child(
                    div()
                        .text_size(px(14.))
                        .line_height(px(20.))
                        .text_color(color("--text-muted"))
                        .child(dc_intl::t("VQ0lXY")),
                )
                .child(
                    div().flex().justify_end().child(
                        div()
                            .id("server-shop-success-err-ok")
                            .h(px(36.))
                            .px(px(18.))
                            .rounded(px(8.))
                            .bg(color("--control-primary-background-default"))
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .text_size(px(14.))
                            .font_weight(FontWeight(600.))
                            .text_color(color("--white"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.server_shop_purchase_success = None;
                                cx.notify();
                            }))
                            .child(dc_intl::t("NX+WJN")),
                    ),
                )
                .into_any_element()
        } else {
            let subtitle = dc_intl::format(
                "X6yvvo",
                &[(
                    "productName",
                    dc_intl::Arg::Str(std::borrow::Cow::Borrowed(&modal.product_name)),
                )],
            );
            let role_granted = modal.role_name.as_deref().map(|role| {
                dc_intl::format(
                    "IeJDKs",
                    &[(
                        "roleName",
                        dc_intl::Arg::Str(std::borrow::Cow::Borrowed(role)),
                    )],
                )
            });
            let has_attachments = !modal.attachments.is_empty();
            let single_attachment = modal.attachments.len() == 1;
            let gid = modal.guild_id;
            let pid = modal.product_id.clone();
            let first_aid = modal.attachments.first().map(|(id, _)| id.clone());

            div()
                .id("server-shop-purchase-success-modal")
                .w(px(500.))
                .rounded(px(12.))
                .bg(color("--background-surface-high"))
                .border_1()
                .border_color(color("--border-subtle"))
                .p(px(24.))
                .flex()
                .flex_col()
                .gap(px(14.))
                .on_click(|_, _, cx| cx.stop_propagation())
                // Header (`dhAgv3` "You're all set." + `X6yvvo`)
                .child(
                    div()
                        .flex()
                        .items_start()
                        .justify_between()
                        .gap(px(12.))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(px(4.))
                                .child(
                                    div()
                                        .text_size(px(20.))
                                        .font_weight(FontWeight(700.))
                                        .text_color(color("--text-strong"))
                                        .child(dc_intl::t("dhAgv3")),
                                )
                                .child(
                                    div()
                                        .text_size(px(14.))
                                        .line_height(px(20.))
                                        .text_color(color("--text-muted"))
                                        .child(SharedString::from(subtitle)),
                                ),
                        )
                        .child(
                            div()
                                .id("server-shop-success-close")
                                .size(px(28.))
                                .flex_none()
                                .cursor_pointer()
                                .flex()
                                .items_center()
                                .justify_center()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.server_shop_purchase_success = None;
                                    cx.notify();
                                }))
                                .child(icon("modal_close", 16., "--icon-subtle")),
                        ),
                )
                // Dynamic description (`A/RnkK`, `IeJDKs`, `9S3QHF`)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .text_size(px(13.))
                        .line_height(px(18.))
                        .text_color(color("--text-default"))
                        .when(has_attachments, |col| col.child(dc_intl::t("A/RnkK")))
                        .when_some(role_granted, |col, msg| col.child(SharedString::from(msg)))
                        .child(dc_intl::t("9S3QHF")),
                )
                // Receipt summary card (`5dWOZX`: "Total paid")
                .child(
                    div()
                        .p(px(14.))
                        .rounded(px(10.))
                        .bg(color("--background-base-lower"))
                        .border_1()
                        .border_color(color("--border-subtle"))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(12.))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(px(2.))
                                .child(
                                    div()
                                        .text_size(px(15.))
                                        .font_weight(FontWeight(700.))
                                        .text_color(color("--text-strong"))
                                        .child(SharedString::from(modal.product_name.clone())),
                                )
                                .child(
                                    div()
                                        .text_size(px(12.))
                                        .text_color(color("--text-muted"))
                                        .child(SharedString::from(format!(
                                            "{} · {}",
                                            modal.product_type, modal.guild_name
                                        ))),
                                ),
                        )
                        .child(
                            div()
                                .flex_none()
                                .flex()
                                .flex_col()
                                .items_end()
                                .child(
                                    div()
                                        .text_size(px(16.))
                                        .font_weight(FontWeight(700.))
                                        .text_color(color("--text-strong"))
                                        .child(SharedString::from(modal.total_paid.clone())),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.))
                                        .text_color(color("--text-muted"))
                                        .child(dc_intl::t("5dWOZX")),
                                ),
                        ),
                )
                // Divider
                .child(div().h(px(1.)).bg(color("--border-subtle")))
                // Unlocked benefits: Downloadable (`HOkHPB`) + Role (`gWBNet`)
                .when(has_attachments, |col| {
                    col.child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(10.))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap(px(4.))
                                    .child(
                                        div()
                                            .text_size(px(13.))
                                            .font_weight(FontWeight(700.))
                                            .text_color(color("--text-strong"))
                                            .child(dc_intl::t("HOkHPB")),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(12.))
                                            .text_color(color("--text-muted"))
                                            .child(SharedString::from(
                                                modal
                                                    .attachments
                                                    .iter()
                                                    .map(|(_, n)| n.as_str())
                                                    .collect::<Vec<_>>()
                                                    .join(", "),
                                            )),
                                    ),
                            )
                            .child(
                                div()
                                    .id("server-shop-download-btn")
                                    .flex_none()
                                    .h(px(34.))
                                    .px(px(14.))
                                    .rounded(px(8.))
                                    .bg(color("--control-primary-background-default"))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .text_size(px(13.))
                                    .font_weight(FontWeight(600.))
                                    .text_color(color("--white"))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if let Some(aid) = first_aid.as_deref() {
                                            let _ = this.requests.send(
                                                crate::net::Request::Rest {
                                                    key: None,
                                                    method: reqwest::Method::POST,
                                                    route: format!(
                                                        "/guilds/{gid}/products/listings/{pid}/attachments/{aid}/download"
                                                    ),
                                                    body: None,
                                                },
                                            );
                                        }
                                        cx.notify();
                                    }))
                                    .child(dc_intl::t(if single_attachment {
                                        "t9bE9b"
                                    } else {
                                        "UyuiUE"
                                    })),
                            ),
                    )
                })
                .when_some(modal.role_name.clone(), |col, role| {
                    col.child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .font_weight(FontWeight(700.))
                                    .text_color(color("--text-strong"))
                                    .child(dc_intl::t("gWBNet")),
                            )
                            .child(
                                div()
                                    .px(px(10.))
                                    .py(px(4.))
                                    .rounded(px(12.))
                                    .bg(color("--background-base-lower"))
                                    .border_1()
                                    .border_color(color("--border-subtle"))
                                    .text_size(px(12.))
                                    .font_weight(FontWeight(600.))
                                    .text_color(color("--text-default"))
                                    .child(SharedString::from(role)),
                            ),
                    )
                })
                .into_any_element()
        };

        Some(
            deferred(
                div()
                    .id("server-shop-purchase-success-backdrop")
                    .occlude()
                    .absolute()
                    .inset_0()
                    .bg(rgba(0x000000b8))
                    .flex()
                    .items_center()
                    .justify_center()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.server_shop_purchase_success = None;
                        cx.notify();
                    }))
                    .child(card),
            )
            .with_priority(6)
            .into_any_element(),
        )
    }

    #[cfg(feature = "capture")]
    pub(crate) fn script_server_shop_success(
        &mut self,
        mode: &str,
        cx: &mut Context<Self>,
    ) -> String {
        if mode.trim() == "close" {
            self.server_shop_purchase_success = None;
            cx.notify();
            return "server-shop-success: closed".into();
        }
        self.server_shop_purchase_success = Some(ServerShopPurchaseSuccessModal {
            guild_id: 100,
            guild_name: "cloudcord fixture".into(),
            product_id: "p1".into(),
            product_name: "Starter Wallpaper Pack".into(),
            product_type: "Bundle".into(),
            total_paid: "$3.99".into(),
            attachments: vec![("a1".into(), "4k-wallpapers.zip".into())],
            role_name: Some("Patron".into()),
            loading: false,
            error: mode.trim() == "error",
        });
        cx.notify();
        format!("server-shop-success: {}", mode.trim())
    }

    /// Server Shop Welcome Header (module 43136: `J4cw1q`, `LvXy/H`, `XyqKh8`, `NY/FIW`,
    /// `rtgp7q`, `NZeik9`, `7JwrlH`).
    pub(super) fn server_shop_welcome_header(
        &self,
        modal: &ServerShopModal,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let username = self
            .stores
            .current_user
            .as_ref()
            .map(|u| {
                u.global_name
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .unwrap_or(&u.username)
                    .to_owned()
            })
            .unwrap_or_else(|| "friend".to_owned());
        let title = if modal.is_creator_preview {
            dc_intl::t("rtgp7q").to_owned()
        } else {
            dc_intl::format(
                "NZeik9",
                &[(
                    "guildName",
                    dc_intl::Arg::Str(std::borrow::Cow::Borrowed(&modal.guild_name)),
                )],
            )
        };
        let greeting = dc_intl::format(
            "7JwrlH",
            &[(
                "username",
                dc_intl::Arg::Str(std::borrow::Cow::Borrowed(&username)),
            )],
        );
        let desc = if modal.is_creator_preview {
            match modal.tab {
                ServerShopTab::Products => dc_intl::t("LvXy/H"),
                ServerShopTab::Subscriptions => dc_intl::t("XyqKh8"),
            }
        } else {
            dc_intl::t("NY/FIW")
        };

        div()
            .id("server-shop-welcome-header")
            .w_full()
            .rounded(px(12.))
            .border_1()
            .border_color(color("--border-subtle"))
            .bg(color("--background-base-lower"))
            .p(px(12.))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(20.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_start()
                    .gap(px(14.))
                    .child(
                        div()
                            .flex_none()
                            .size(px(52.))
                            .rounded(px(14.))
                            .bg(rgba(0x5865f233))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icon("storefront_store", 26., "--white")),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .child(
                                div()
                                    .text_size(px(18.))
                                    .line_height(px(22.))
                                    .font_weight(FontWeight(700.))
                                    .text_color(color("--text-strong"))
                                    .truncate()
                                    .child(title),
                            )
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .font_weight(FontWeight(600.))
                                    .text_color(color("--text-link"))
                                    .child(greeting),
                            )
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .line_height(px(18.))
                                    .text_color(color("--text-default"))
                                    .child(desc),
                            )
                            .child(
                                div()
                                    .id("server-shop-show-more")
                                    .mt(px(2.))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .gap(px(4.))
                                    .text_size(px(12.))
                                    .font_weight(FontWeight(600.))
                                    .text_color(color("--text-strong"))
                                    .child(dc_intl::t("J4cw1q"))
                                    .child(icon("shop_arrow_right", 12., "--text-strong"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if let Some(m) = this.server_shop_modal.as_mut() {
                                            m.description_modal_open = true;
                                            cx.notify();
                                        }
                                    })),
                            ),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .w(px(180.))
                    .h(px(88.))
                    .rounded(px(10.))
                    .bg(gpui::linear_gradient(
                        135.,
                        gpui::linear_color_stop(rgba(0x5865f255), 0.),
                        gpui::linear_color_stop(rgba(0xeb459e44), 1.),
                    ))
                    .border_1()
                    .border_color(color("--border-subtle"))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon("storefront_badge", 34., "--white")),
            )
            .into_any_element()
    }

    pub(crate) fn open_server_shop(&mut self, guild_id: Id, cx: &mut Context<Self>) {
        let listings_key = format!("{KEY_PREFIX}listings:{guild_id}");
        let settings_key = format!("{KEY_PREFIX}settings:{guild_id}");
        if !self.fetched.contains_key(&listings_key) {
            let _ = self.requests.send(crate::net::Request::Fetch {
                key: listings_key.clone(),
                route: format!("/guilds/{guild_id}/product-listings?published_only=true"),
            });
        }
        if !self.fetched.contains_key(&settings_key) {
            let _ = self.requests.send(crate::net::Request::Fetch {
                key: settings_key.clone(),
                route: format!("/guilds/{guild_id}/role-subscriptions/settings"),
            });
        }
        let guild = self.stores.guild(guild_id);
        let guild_name = guild
            .map(|g| g.name.clone())
            .unwrap_or_else(|| "Server Shop".to_owned());
        let products = self
            .fetched
            .get(&listings_key)
            .map(|body| {
                parse_server_shop_products(body, |role_id| {
                    let g = guild?;
                    let name = g.roles.get(&role_id)?.clone();
                    let color = g.role_info.get(&role_id).map(|r| r.color).unwrap_or(0);
                    Some((name, color))
                })
            })
            .unwrap_or_default();
        let description = self
            .fetched
            .get(&settings_key)
            .and_then(|body| body["description"].as_str())
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        self.server_shop_modal = Some(ServerShopModal {
            guild_id,
            guild_name,
            tab: ServerShopTab::Products,
            products,
            is_creator_preview: false,
            is_tab_layout: true,
            promo_dismissed: false,
            detail: None,
            report: None,
            unavailable_alert: false,
            description,
            description_modal_open: false,
            sort_option: ServerShopSort::NewestArrivals,
            default_sort_option: ServerShopSort::NewestArrivals,
            sort_menu_open: false,
        });
        cx.notify();
    }

    pub(in crate::ui) fn server_shop_fetched(
        &mut self,
        key: &str,
        body: &serde_json::Value,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(rest) = key.strip_prefix(KEY_PREFIX) else {
            return false;
        };
        if body["fetch_failed"] == true {
            return true;
        }
        self.fetched.insert(key.to_owned(), body.clone());
        if let Some(guild_str) = rest.strip_prefix("listings:")
            && let Ok(guild_id) = guild_str.parse::<Id>()
        {
            let guild = self.stores.guild(guild_id);
            let parsed = parse_server_shop_products(body, |role_id| {
                let g = guild?;
                let name = g.roles.get(&role_id)?.clone();
                let color = g.role_info.get(&role_id).map(|r| r.color).unwrap_or(0);
                Some((name, color))
            });
            if let Some(modal) = self
                .server_shop_modal
                .as_mut()
                .filter(|m| m.guild_id == guild_id)
            {
                modal.products = parsed;
            }
            cx.notify();
            return true;
        }
        if let Some(guild_str) = rest.strip_prefix("settings:")
            && let Ok(guild_id) = guild_str.parse::<Id>()
        {
            let desc = body["description"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            if let Some(modal) = self
                .server_shop_modal
                .as_mut()
                .filter(|m| m.guild_id == guild_id)
            {
                modal.description = desc;
            }
            cx.notify();
            return true;
        }
        true
    }
}

pub(crate) fn parse_server_shop_products(
    body: &serde_json::Value,
    mut role_lookup: impl FnMut(Id) -> Option<(String, u32)>,
) -> Vec<ServerShopProduct> {
    let Some(items) = body
        .as_array()
        .or_else(|| body["listings"].as_array())
        .or_else(|| body["product_listings"].as_array())
    else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| {
            let id = item["id"]
                .as_str()
                .map(str::to_owned)
                .or_else(|| item["id"].as_u64().map(|v| v.to_string()))?;
            let name = item["name"].as_str().unwrap_or_default().to_owned();
            let description = item["description"].as_str().unwrap_or_default().to_owned();
            let published = item["published"].as_bool().unwrap_or(true);
            let has_entitlement = item["has_entitlement"].as_bool().unwrap_or(false);
            let price = if let Some(amount) = item["price"]["amount"].as_i64() {
                let currency = item["price"]["currency"].as_str().unwrap_or("usd");
                dc_state::premium::format_minor(amount, currency)
            } else if let Some(tier) = item["price_tier"].as_i64() {
                dc_state::premium::format_minor(tier, "usd")
            } else {
                String::new()
            };
            let attachments: Vec<(String, String, u64)> = item["attachments"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|att| {
                    let aid = att["id"]
                        .as_str()
                        .map(str::to_owned)
                        .or_else(|| att["id"].as_u64().map(|v| v.to_string()))?;
                    let fname = att["filename"]
                        .as_str()
                        .or_else(|| att["name"].as_str())
                        .unwrap_or("attachment")
                        .to_owned();
                    let size = att["size"]
                        .as_u64()
                        .or_else(|| att["size_bytes"].as_u64())
                        .unwrap_or(0);
                    Some((aid, fname, size))
                })
                .collect();
            let role = item["role_id"]
                .as_str()
                .and_then(|s| s.parse::<Id>().ok())
                .or_else(|| item["role_id"].as_u64())
                .and_then(&mut role_lookup)
                .or_else(|| {
                    item["role"]["name"].as_str().map(|rname| {
                        (
                            rname.to_owned(),
                            item["role"]["color"].as_u64().unwrap_or(0) as u32,
                        )
                    })
                });
            let is_bundle = item["sku_type"].as_u64() == Some(3)
                || (!attachments.is_empty() && role.is_some());
            let image_url = item["image_url"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .or_else(|| {
                    let asset_id = item["image_asset"]["id"]
                        .as_str()
                        .or_else(|| item["thumbnail"]["id"].as_str())?;
                    let app_id = item["image_asset"]["application_id"]
                        .as_str()
                        .or_else(|| item["application_id"].as_str())?;
                    Some(format!(
                        "https://cdn.discordapp.com/app-assets/{app_id}/{asset_id}.png?size=512"
                    ))
                });
            Some(ServerShopProduct {
                id,
                name,
                price,
                is_bundle,
                description,
                attachments,
                role,
                has_entitlement,
                image_url,
                is_draft: !published,
                show_unlock_badge: !has_entitlement,
                published,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn listings_parse_products_prices_attachments_and_roles() {
        use super::*;
        let payload = serde_json::json!([
            {
                "id": "901",
                "name": "Sound Pack",
                "description": "WAV kit",
                "published": true,
                "has_entitlement": false,
                "price": { "amount": 499, "currency": "usd" },
                "attachments": [{ "id": "a1", "filename": "kit.zip", "size": 2048 }],
                "role_id": "55"
            },
            {
                "id": "902",
                "name": "Draft Badge",
                "published": false,
                "price_tier": 299
            }
        ]);
        let products = parse_server_shop_products(&payload, |id| {
            (id == 55).then(|| ("VIP".to_owned(), 0xff00aa))
        });
        assert_eq!(products.len(), 2);
        assert_eq!(products[0].price, "$4.99");
        assert!(products[0].is_bundle);
        assert_eq!(products[0].role, Some(("VIP".to_owned(), 0xff00aa)));
        assert_eq!(products[0].attachments.len(), 1);
        assert_eq!(products[1].price, "$2.99");
        assert!(products[1].is_draft);
        assert!(!products[1].published);
    }
    #[test]
    fn all_18_keys_of_server_shop_38137_resolve() {
        for key in [
            "qe4kTa", "WAI6xu", "odvTUp", "0JFpRW", "KzCF/6", "jqz+ly", "ycs4oO", "827i8I",
            "GF433I", "U2hvDo", "w/TNGT", "ih4QMU", "umfZ8q", "F4Z0nV", "pzTFpM", "YF35pV",
            "r30bky", "al5EXL", "xPum5Q", "D98gRz", "wdo1oB",
        ] {
            assert!(!dc_intl::t(key).is_empty(), "empty key {key}");
        }
        assert_eq!(dc_intl::t("xPum5Q"), "Read up on the shop");
        assert_eq!(dc_intl::t("wdo1oB"), "Sounds good");
    }

    #[test]
    fn server_shop_sort_324269_order_prices_and_intl() {
        use super::*;
        for key in [
            "4jfWTK", "mBvLev", "3b//lO", "5tzSRP", "WWIr54", "WlSInQ", "uOU7P1",
        ] {
            assert!(dc_intl::has_key(key), "missing 324269 key {key}");
        }
        let mk = |name: &str, price: &str| ServerShopProduct {
            id: name.into(),
            name: name.into(),
            price: price.into(),
            is_bundle: false,
            description: String::new(),
            attachments: Vec::new(),
            role: None,
            has_entitlement: false,
            image_url: None,
            is_draft: false,
            show_unlock_badge: false,
            published: true,
        };
        let list = vec![
            mk("Zeta", "$9.99"),
            mk("Alpha", "$2.50"),
            mk("Beta", "$5.00"),
        ];
        assert_eq!(
            sorted_server_shop_indices(&list, ServerShopSort::PriceAsc),
            vec![1, 2, 0]
        );
        assert_eq!(
            sorted_server_shop_indices(&list, ServerShopSort::PriceDesc),
            vec![0, 2, 1]
        );
        assert_eq!(
            sorted_server_shop_indices(&list, ServerShopSort::Name),
            vec![1, 2, 0]
        );
        assert_eq!(
            sorted_server_shop_indices(&list, ServerShopSort::NewestArrivals),
            vec![0, 1, 2]
        );
    }
}
