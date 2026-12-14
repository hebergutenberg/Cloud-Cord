//! The product modal (`modalRoot_fEFP8r`): the information rail at the left with the price and the Buy and gift buttons,
//! and the preview at the right (a profile card and a chat line wearing the item). Buy, gift and "Buy with Orbs" stop at
//! the checkout summary: no purchase request, payment data or Orbs spend is ever sent from here. Official modules
//! followed: 987421 (the buttons), 44120 (the checkout), 786953 (the modal).

use super::cards::{
    decoration_preview_label, item_static, nameplate_palette_gradient, nameplate_preview_label,
    orbs_badge,
};
use super::data::{self, Product, item_animated};
use super::{Root, color, icon, text};
use crate::parity::Parity;
use crate::ui::motion::Posed as _;
use gpui::{
    AnyElement, BoxShadow, Context, IntoElement, ObjectFit, SharedString, Window, deferred, div,
    img, linear_color_stop, linear_gradient, point, prelude::*, px,
};

/// The checkout the Buy and gift buttons open.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Checkout {
    pub sku: String,
    pub gift: bool,
    /// The Orbs "Review" step instead of the money checkout.
    pub orbs: bool,
    pub stage: ClaimStage,
    /// The critical notice at the top of the Orbs review (`orb-checkout-error-notice`).
    pub error: Option<&'static str>,
    /// Entitlement reads made since the order was signed.
    pub reads: usize,
    /// Whether the granted entitlement is already used up (Nitro credits start at once).
    pub consumed: bool,
}

/// Where an Orbs claim is: the review, the three orders calls in flight, the end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ClaimStage {
    Review,
    Working,
    Done,
}

impl Root {
    pub(in crate::ui) fn shop_open_product(&mut self, sku: &str, cx: &mut Context<Self>) {
        self.shop.modal = Some(sku.to_owned());
        self.shop.bundle_slide = 0;
        self.shop.checkout = None;
        self.shop.fiat_checkout = None;
        self.release_gift_box_if_unused(cx);
        self.shop
            .modal_scroll
            .set_offset(gpui::point(px(0.), px(0.)));
        if !self.shop.products.contains_key(sku) {
            self.shop_request(&format!("shop:product:{sku}"), data::product_route(sku));
        }
        cx.notify();
    }

    pub(in crate::ui) fn shop_close_modal(&mut self, cx: &mut Context<Self>) {
        if self.shop_escape_checkout(cx) {
            return;
        }
        if self.shop.checkout.is_some() {
            self.shop.checkout = None;
        } else {
            self.shop.modal = None;
        }
        cx.notify();
    }

    /// "Buy for ..." and the gift button: opens the checkout flow (module 661925 gates unverified accounts).
    pub(super) fn shop_buy(&mut self, sku: &str, gift: bool, cx: &mut Context<Self>) {
        self.shop_buy_for(sku, gift, None, false, cx);
    }

    pub(super) fn shop_buy_for(
        &mut self,
        sku: &str,
        gift: bool,
        recipient_id: Option<dc_state::Id>,
        from_wishlist: bool,
        cx: &mut Context<Self>,
    ) {
        #[cfg(not(feature = "capture"))]
        if !self.stores.account.verified {
            self.open_verify_email_before_purchase(cx);
            return;
        }
        let product = self.shop_product(sku);
        if product.is_none() && !self.shop.products.contains_key(sku) {
            self.shop_request(&format!("shop:product:{sku}"), data::product_route(sku));
        }
        if !gift && self.shop_claimable(sku) {
            self.shop_send_keyed("shop:claim", data::claim_premium(sku));
            cx.notify();
            return;
        }
        let orbs = !gift && product.as_ref().is_some_and(Product::orbs_exclusive);
        if orbs {
            self.shop_buy_with_orbs(sku, cx);
            return;
        }
        self.shop.checkout = None;
        if !gift && self.shop.modal.is_none() {
            self.shop.modal = Some(sku.to_owned());
        }
        self.shop_open_fiat_checkout_for(sku, gift, recipient_id, from_wishlist, cx);
    }

    /// Whether the current user already owns `sku` via collectibles purchases or active entitlements.
    pub(super) fn shop_owns_sku(&self, sku: &str) -> bool {
        self.shop.owned_skus.contains(sku)
            || self.stores.entitlements_for_sku(sku).is_some_and(|list| {
                list.iter()
                    .any(|e| e.raw["deleted"].as_bool() != Some(true))
            })
    }

    /// Opens the Orbs checkout modal for any Orbs-eligible item (exclusive or dual-currency).
    pub(super) fn shop_buy_with_orbs(&mut self, sku: &str, cx: &mut Context<Self>) {
        #[cfg(not(feature = "capture"))]
        if !self.stores.account.verified {
            self.open_verify_email_before_purchase(cx);
            return;
        }
        if self.shop_product(sku).is_none() && !self.shop.products.contains_key(sku) {
            self.shop_request(&format!("shop:product:{sku}"), data::product_route(sku));
        }
        self.shop.fiat_checkout = None;
        self.release_gift_box_if_unused(cx);
        self.shop.checkout = Some(Checkout {
            sku: sku.to_owned(),
            gift: false,
            orbs: true,
            stage: ClaimStage::Review,
            error: None,
            reads: 0,
            consumed: false,
        });
        if self.shop.modal.is_none() {
            self.shop.modal = Some(sku.to_owned());
        }
        cx.notify();
    }

    /// The heart (module 124557): optimistic toggle guarded by `wishlist_busy`, announces
    /// `3T2jbf` ("Added to your Wishlist") + opens `38884` NUX modal on first add, or
    /// `DSXOiP` ("Removed from your Wishlist"), and reverts with `F8FvUy` on error.
    pub(in crate::ui) fn shop_toggle_wishlist(&mut self, sku: &str, cx: &mut Context<Self>) {
        if self.shop.wishlist_busy {
            return;
        }
        self.shop.wishlist_busy = true;
        let removed = self.shop.wishlist.remove(sku);
        if removed {
            match self.shop.wishlist_id.clone() {
                Some(id) => {
                    self.shop.wishlist_order.retain(|s| s != sku);
                    self.shop_send(data::wishlist_remove(&id, sku));
                    self.put_app_toast(dc_intl::t("DSXOiP").to_owned(), true, cx);
                }
                None => {
                    self.shop.wishlist.insert(sku.to_owned());
                    self.put_app_toast(dc_intl::t("F8FvUy").to_owned(), false, cx);
                }
            }
        } else {
            self.shop.wishlist.insert(sku.to_owned());
            if !self.shop.wishlist_order.iter().any(|s| s == sku) {
                self.shop.wishlist_order.push(sku.to_owned());
            }
            self.shop_send(data::wishlist_add(sku));
            self.put_app_toast(dc_intl::t("3T2jbf").to_owned(), true, cx);
            if !self.shop.wishlist_nux_seen {
                self.shop.wishlist_nux_seen = true;
                self.shop.wishlist_nux_sku = Some(sku.to_owned());
            }
        }
        self.shop.wishlist_busy = false;
        cx.notify();
    }

    /// Capture helper for module 38884 ("Added to your Wishlist!" NUX modal: `wishlist-nux open|close`).
    #[cfg(feature = "capture")]
    pub(crate) fn script_wishlist_nux(&mut self, arg: &str, cx: &mut Context<Self>) -> String {
        if arg.trim() == "close" {
            self.shop.wishlist_nux_sku = None;
            cx.notify();
            return "wishlist-nux: closed".to_owned();
        }
        self.shop.wishlist_nux_sku = Some(arg.trim().to_owned());
        cx.notify();
        "wishlist-nux: open".to_owned()
    }

    /// Renders `"Added to your Wishlist!"` NUX modal (module 38884: `L4Wg3B`, `SXb73A`,
    /// `TxBQzD` "View Wishlist", `tM4PUv` "Sounds good!", `480px`, purple gradient header).
    pub(in crate::ui) fn wishlist_nux_overlay(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let sku = self.shop.wishlist_nux_sku.as_ref()?;
        let product_name = self
            .shop_product(sku)
            .map(|p| p.name.clone())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| "Collectible Item".to_owned());
        let card = div()
            .id("wishlist-nux-modal")
            .occlude()
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .relative()
            .w(px(480.))
            .rounded(px(12.))
            .overflow_hidden()
            .border_1()
            .border_color(color("--border-subtle"))
            .bg(color("--background-base-low"))
            .flex()
            .flex_col()
            .child(
                div()
                    .w_full()
                    .h(px(184.))
                    .bg(gpui::linear_gradient(
                        135.,
                        gpui::linear_color_stop(gpui::rgba(0x7c3aedff), 0.),
                        gpui::linear_color_stop(gpui::rgba(0x5865f2ff), 1.),
                    ))
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(10.))
                    .child(
                        div()
                            .size(px(80.))
                            .rounded(px(16.))
                            .bg(gpui::rgba(0xffffff22))
                            .border_1()
                            .border_color(gpui::rgba(0xffffff44))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icon("golive_heart", 38., "--white")),
                    )
                    .child(text(13., 18., 600., "--white").child(product_name)),
            )
            .child(
                div()
                    .id("wishlist-nux-close")
                    .absolute()
                    .top(px(10.))
                    .right(px(10.))
                    .size(px(28.))
                    .rounded(px(6.))
                    .bg(gpui::rgba(0x00000044))
                    .hover(|s| s.bg(gpui::rgba(0x00000066)))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .justify_center()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.shop.wishlist_nux_sku = None;
                        cx.notify();
                    }))
                    .child(icon("close", 16., "--white")),
            )
            .child(
                div()
                    .px(px(32.))
                    .pt(px(24.))
                    .pb(px(28.))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(10.))
                    .text_center()
                    .child(text(22., 28., 700., "--text-strong").child(dc_intl::t("L4Wg3B")))
                    .child(text(14., 20., 400., "--text-muted").child(dc_intl::t("SXb73A")))
                    .child(
                        div()
                            .mt(px(14.))
                            .w_full()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                div()
                                    .id("wishlist-nux-view")
                                    .flex_1()
                                    .h(px(40.))
                                    .rounded(px(8.))
                                    .border_1()
                                    .border_color(color("--border-subtle"))
                                    .bg(color("--control-secondary-background-default"))
                                    .hover(|s| s.bg(color("--control-secondary-background-hover")))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(
                                        text(14., 18., 600., "--text-strong")
                                            .child(dc_intl::t("TxBQzD")),
                                    )
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.shop.wishlist_nux_sku = None;
                                        this.shop.modal = None;
                                        if let Some(me) =
                                            this.stores.current_user.as_ref().map(|u| u.id)
                                        {
                                            this.open_full_profile(me, window, cx);
                                        }
                                        cx.notify();
                                    })),
                            )
                            .child(
                                div()
                                    .id("wishlist-nux-done")
                                    .flex_1()
                                    .h(px(40.))
                                    .rounded(px(8.))
                                    .bg(color("--control-primary-background-default"))
                                    .hover(|s| s.bg(color("--control-primary-background-hover")))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(
                                        text(14., 18., 600., "--white").child(dc_intl::t("tM4PUv")),
                                    )
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.shop.wishlist_nux_sku = None;
                                        cx.notify();
                                    })),
                            ),
                    ),
            );
        Some(
            deferred(
                div()
                    .id("wishlist-nux-backdrop")
                    .occlude()
                    .absolute()
                    .inset_0()
                    .bg(gpui::rgba(0x000000b3))
                    .flex()
                    .items_center()
                    .justify_center()
                    .on_mouse_down(
                        gpui::MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.shop.wishlist_nux_sku = None;
                            cx.notify();
                        }),
                    )
                    .child(card),
            )
            .with_priority(96)
            .into_any_element(),
        )
    }

    /// A Nitro subscriber's free claim ("Add to your collection"): a Nitro-tier product whose Nitro price is zero.
    pub(super) fn shop_claimable(&self, sku: &str) -> bool {
        self.shop_has_nitro()
            && self.shop_product(sku).is_some_and(|product| {
                product.premium_type.is_some()
                    && product
                        .fiat_price(true)
                        .is_some_and(|price| price.amount == 0)
            })
    }

    /// The Orbs button state of a product against the current balance.
    pub(super) fn shop_orb_state(&self, product: &Product) -> data::OrbButton {
        data::OrbButton::check(
            product.orb_price(self.shop_has_nitro()),
            self.shop.balance,
        )
    }

    /// "Claim with Orbs": the orders API chain of the official checkout. Create the order, sign it, read the
    /// entitlements, then refetch the balance. The button is inert unless the balance covers the price.
    fn shop_claim_orbs(&mut self, cx: &mut Context<Self>) {
        let Some(checkout) = self.shop.checkout.clone() else {
            return;
        };
        let Some(product) = self.shop_product(&checkout.sku) else {
            return;
        };
        if checkout.stage != ClaimStage::Review
            || self.shop_orb_state(&product) != data::OrbButton::Ready
        {
            return;
        }
        if let Some(open) = self.shop.checkout.as_mut() {
            open.stage = ClaimStage::Working;
            open.error = None;
            open.reads = 0;
        }
        self.shop_send_keyed("shop:order:create", data::orb_order_create(&checkout.sku));
        cx.notify();
    }

    /// The answers of the claim chain: create, sign, optional sign polling, then entitlement reads (`redeemVirtualCurrency` of module
    /// 715054). A refused signing or any failed step puts the official notice on the review; an order with no
    /// entitlement after the last wait puts the "taking longer" notice.
    pub(super) fn shop_order_fetched(
        &mut self,
        key: &str,
        body: &serde_json::Value,
        cx: &mut Context<Self>,
    ) {
        let reads = self.shop.checkout.as_ref().map_or(0, |open| open.reads);
        match data::claim_next(key, body, reads) {
            data::ClaimNext::Refused => {
                if let Some(open) = self.shop.checkout.as_mut() {
                    open.stage = ClaimStage::Review;
                }
            }
            data::ClaimNext::Sign { order, revision } => {
                self.shop_send_keyed("shop:order:sign", data::order_sign(&order, revision));
                self.shop.order = Some(order);
            }
            data::ClaimNext::PollSign { attempt } => self.shop_poll_order_sign(attempt, cx),
            data::ClaimNext::Entitlements { attempt } => self.shop_read_entitlements(attempt, cx),
            data::ClaimNext::Done { consumed } => {
                if let Some(open) = self.shop.checkout.as_mut() {
                    open.stage = ClaimStage::Done;
                    open.consumed = consumed;
                }
                self.shop_refresh_purchases();
                let _ = self.requests.send(crate::net::Request::Fetch {
                    key: "shop:balance".to_owned(),
                    route: data::BALANCE_ROUTE.to_owned(),
                });
            }
            data::ClaimNext::Fail(text) => {
                if let Some(open) = self.shop.checkout.as_mut() {
                    open.stage = ClaimStage::Review;
                    open.error = Some(text);
                }
            }
            data::ClaimNext::Ignore => {}
        }
        cx.notify();
    }

    /// Polls `GET /billing/orders/<id>` when order signing returned `ORDER_SIGNING_IN_PROGRESS`.
    fn shop_poll_order_sign(&mut self, attempt: usize, cx: &mut Context<Self>) {
        let Some(id) = self.shop.order.clone() else {
            return;
        };
        let delay = data::ORDER_SIGN_POLL_DELAYS_MS
            .get(attempt)
            .copied()
            .unwrap_or(1_000);
        self.shop_delayed_order_get(
            attempt,
            delay,
            "shop:order:poll",
            data::order_get_route(&id),
            cx,
        );
    }

    /// One read of the signed order's entitlements, after the wait that belongs to the attempt.
    fn shop_read_entitlements(&mut self, attempt: usize, cx: &mut Context<Self>) {
        let Some(id) = self.shop.order.clone() else {
            return;
        };
        let delay = attempt
            .checked_sub(1)
            .and_then(|at| data::ENTITLEMENT_DELAYS_MS.get(at))
            .copied()
            .unwrap_or(0);
        self.shop_delayed_order_get(
            attempt,
            delay,
            "shop:order:entitlements",
            data::order_entitlements_route(&id),
            cx,
        );
    }

    /// Shared delayed `GET /billing/orders/<id>...` dispatcher for sign polling and entitlement settlement.
    fn shop_delayed_order_get(
        &mut self,
        attempt: usize,
        delay: u64,
        key: &'static str,
        route: String,
        cx: &mut Context<Self>,
    ) {
        if let Some(open) = self.shop.checkout.as_mut() {
            open.reads = attempt;
        }
        let requests = self.requests.clone();
        cx.spawn(async move |_, cx| {
            if delay > 0 {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(delay))
                    .await;
            }
            let _ = requests.send(crate::net::Request::Rest {
                key: Some(key.to_owned()),
                method: reqwest::Method::GET,
                route,
                body: None,
            });
        })
        .detach();
    }

    fn shop_send_keyed(&mut self, key: &str, write: data::Write) {
        let method = match write.method {
            "POST" => reqwest::Method::POST,
            "DELETE" => reqwest::Method::DELETE,
            "PUT" => reqwest::Method::PUT,
            _ => reqwest::Method::PATCH,
        };
        let _ = self.requests.send(crate::net::Request::Rest {
            key: Some(key.to_owned()),
            method,
            route: write.route,
            body: write.body,
        });
    }

    /// Sends a `data::Write` through the REST request path.
    fn shop_send(&mut self, write: data::Write) {
        let method = match write.method {
            "POST" => reqwest::Method::POST,
            "DELETE" => reqwest::Method::DELETE,
            "PUT" => reqwest::Method::PUT,
            _ => reqwest::Method::PATCH,
        };
        let _ = self.requests.send(crate::net::Request::Rest {
            key: Some("shop:wishlist".to_owned()),
            method,
            route: write.route,
            body: write.body,
        });
    }

    pub(in crate::ui) fn shop_modal(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let Some(sku) = self.shop.modal.clone() else {
            // Mount standalone `Send a gift` / fiat checkout directly without popping the Shop product modal behind it.
            let checkout = self.shop_fiat_checkout_modal(window, cx)?;
            return Some(deferred(checkout).with_priority(3).into_any_element());
        };
        let product = self.shop_product(&sku);
        let width = (f32::from(window.viewport_size().width) - 48.).clamp(320., 945.);
        let height = (f32::from(window.viewport_size().height) - 96.).clamp(300., 650.);
        let body: AnyElement = match product {
            Some(product) => self.shop_modal_body(&product, height, window, cx),
            None => div()
                .relative()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .id("shop-modal-close")
                        .absolute()
                        .top(px(16.))
                        .right(px(16.))
                        .size(px(32.))
                        .rounded(px(8.))
                        .bg(color("--background-base-lower"))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.shop_close_modal(cx);
                        }))
                        .child(icon("shop_close_16", 16., "--text-strong")),
                )
                .child(text(14., 18., 500., "--text-muted").child(dc_intl::tr("Loading...")))
                .into_any_element(),
        };
        let checkout = self
            .shop_fiat_checkout_modal(window, cx)
            .or_else(|| self.shop_checkout(window, cx));
        let modal = div()
            .parity("shop-modal")
            .occlude()
            .relative()
            .w(px(width))
            .h(px(height))
            .rounded(px(12.))
            .overflow_hidden()
            .bg(color("--modal-background"))
            .flex()
            .child(body);
        let pose = crate::ui::motion::modal_pose("shop-modal");
        Some(
            deferred(
                div()
                    .id("shop-modal-layer")
                    .occlude()
                    .absolute()
                    .inset_0()
                    .bg(pose.dim(color("--background-scrim")))
                    .flex()
                    .items_center()
                    .justify_center()
                    .on_click(cx.listener(|this, _, _, cx| this.shop_close_modal(cx)))
                    .child(modal.posed(pose))
                    .children(checkout),
            )
            .with_priority(3)
            .into_any_element(),
        )
    }

    fn shop_modal_body(
        &mut self,
        product: &Product,
        modal_height: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let nitro = self.shop_has_nitro();
        let selected_variant = self.shop_active_variant_index(product);
        let resolved_variant = product.resolved_variant(selected_variant);
        let orbs_only = resolved_variant.orbs_exclusive();
        let sku = product.sku_id.clone();
        let action_sku = if resolved_variant.sku_id.is_empty() {
            sku.clone()
        } else {
            resolved_variant.sku_id.clone()
        };
        let slide = self
            .shop
            .bundle_slide
            .min(resolved_variant.items.len().saturating_sub(1));
        let view = resolved_variant.slide(slide);
        let kind = view.kind;
        let category = self
            .shop
            .home
            .categories
            .iter()
            .chain(self.shop.orbs.categories.iter())
            .chain(self.shop.collections.iter())
            .find(|category| category.sku_id == product.category_sku_id)
            .cloned();
        let banner = category
            .as_ref()
            .filter(|_| !orbs_only)
            .and_then(|category| category.pdp_bg_url.clone())
            .and_then(|url| self.shop_img_box(&url, 640., 640.));
        let collection_info = category.map(|category| (category.sku_id, category.name));
        let wished = self.shop.wishlist.contains(&action_sku);
        let variant_purchased = product.kind == data::KIND_VARIANTS_GROUP
            && product
                .variants
                .get(selected_variant)
                .is_some_and(|v| v.purchased);
        let owned = variant_purchased || self.shop_owns_sku(&action_sku);
        let orb_price = resolved_variant.orb_price(nitro).cloned();
        let dual_orbs = !orbs_only && orb_price.is_some();
        let nitro_only_locked = !nitro
            && resolved_variant.premium_type.is_some()
            && resolved_variant
                .fiat_price(true)
                .is_some_and(|p| p.amount == 0)
            && resolved_variant.fiat_price(false).is_none();
        let can_use_now = !data::is_fractional_nitro(&action_sku)
            && action_sku != data::ORB_BADGE
            && !data::use_now_writes(&resolved_variant).is_empty();
        let price = if orbs_only {
            orb_price.clone()
        } else {
            resolved_variant
                .fiat_price(nitro)
                .cloned()
                .or_else(|| orb_price.clone())
        };
        let nitro_price = (!nitro && !orbs_only && !nitro_only_locked)
            .then(|| resolved_variant.fiat_price(true).cloned())
            .flatten();
        let left_preview = if view.kind == data::KIND_NAMEPLATE {
            self.shop_modal_nameplate_left_preview(&view, window, cx)
        } else {
            self.shop_preview(&view, "modal", 330., true, true, window, cx)
        };
        let claimable = self.shop_claimable(&action_sku);
        let orb_state = self.shop_orb_state(&resolved_variant);
        let orb_amount = orb_price
            .as_ref()
            .map(|price| price.amount)
            .unwrap_or_default();
        let use_mode = owned && can_use_now;
        let show_gift = !orbs_only && (price.is_some() || nitro_only_locked);
        let buy_label = if use_mode {
            dc_intl::t("MAS7uK").to_owned()
        } else if nitro_only_locked {
            dc_intl::t("sEAnVH").to_owned()
        } else {
            match (&price, orbs_only) {
                (Some(_), false) if claimable => {
                    dc_intl::tr("Add to your collection").to_owned()
                }
                (Some(price), false) => {
                    dc_intl::format("cEgfX9", &[("price", price.text().into())])
                }
                (Some(_), true) => dc_intl::tr("Redeem").to_owned(),
                _ => dc_intl::tr("Unavailable").to_owned(),
            }
        };
        let buy = {
            let sku = action_sku.clone();
            let use_product = resolved_variant.clone();
            let blocked =
                !use_mode && !nitro_only_locked && orbs_only && orb_state != data::OrbButton::Ready;
            let button = div()
                .id("shop-modal-buy")
                .parity("shop-modal-buy")
                .h(px(40.))
                .w(px(if !show_gift { 282. } else { 234. }))
                .rounded(px(8.))
                .bg(color("--background-brand"))
                .flex()
                .items_center()
                .justify_center()
                .gap(px(4.))
                .when(blocked, |button| button.opacity(0.5).cursor_not_allowed())
                .when(!blocked, |button| {
                    button
                        .cursor_pointer()
                        .hover(|button| button.bg(color("--brand-560")))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            if use_mode {
                                this.shop_collected_act(
                                    data::CollectedAction::UseNow,
                                    &use_product,
                                    cx,
                                );
                            } else if nitro_only_locked {
                                this.open_purchase(false, cx);
                            } else if orbs_only {
                                this.shop_buy_with_orbs(&sku, cx);
                            } else {
                                this.shop_buy(&sku, false, cx);
                            }
                        }))
                })
                .child(text(16., 20., 500., "--white").child(buy_label))
                .when(orbs_only && !use_mode && !nitro_only_locked, |button| {
                    button
                        .child(icon("shop_orb_18", 18., "--white"))
                        .child(text(16., 20., 500., "--white").child(orb_amount.to_string()))
                });
            let tip = orb_state
                .modal_tip()
                .filter(|_| orbs_only && !use_mode && !nitro_only_locked);
            match tip {
                Some(tip) => self
                    .with_tip(
                        "shop-modal-buy-tip",
                        crate::ui::tooltip::Tip::text(tip, crate::ui::tooltip::Side::Top),
                        button,
                        cx,
                    )
                    .into_any_element(),
                None => button.into_any_element(),
            }
        };
        let orbs_btn = orb_price.as_ref().filter(|_| !owned && dual_orbs).map(|orb_p| {
            let sku = action_sku.clone();
            let blocked = orb_state != data::OrbButton::Ready;
            let button = div()
                .id("shop-modal-claim-orbs")
                .h(px(36.))
                .w(px(282.))
                .rounded(px(8.))
                .bg(color("--control-secondary-background-default"))
                .flex()
                .items_center()
                .justify_center()
                .when(blocked, |button| button.opacity(0.5).cursor_not_allowed())
                .when(!blocked, |button| {
                    button
                        .cursor_pointer()
                        .hover(|button| button.bg(color("--control-secondary-background-hover")))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.shop_buy_with_orbs(&sku, cx);
                        }))
                })
                .child(super::cards::orbs_redeem_row(
                    orb_p.amount,
                    14.,
                    18.,
                    600.,
                    16.,
                    "--text-strong",
                ));
            match orb_state.modal_tip() {
                Some(tip) => self
                    .with_tip(
                        "shop-modal-claim-orbs-tip",
                        crate::ui::tooltip::Tip::text(tip, crate::ui::tooltip::Side::Top),
                        button,
                        cx,
                    )
                    .into_any_element(),
                None => button.into_any_element(),
            }
        });
        // Module 878112: "Send a gift" over the button, which is named "Send a gift, {product}".
        let gift = {
            let sku = action_sku.clone();
            let button = div()
                .id("shop-modal-gift")
                .aria_label(super::cards::gift_button_label(&product.name))
                .size(px(40.))
                .flex_none()
                .rounded(px(8.))
                .bg(color("--background-brand"))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(|button| button.bg(color("--brand-560")))
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.shop_buy(&sku, true, cx);
                }))
                .child(icon("shop_gift_modal", 20., "--white"));
            self.with_tip(
                "shop-modal-gift-tip",
                crate::ui::tooltip::Tip::text(dc_intl::t("JCFN/y"), crate::ui::tooltip::Side::Top),
                button,
                cx,
            )
        };
        let make_owned_pill = || {
            div()
                .ml(px(8.))
                .px(px(8.))
                .py(px(2.))
                .rounded(px(999.))
                .bg(color("--background-feedback-mod-positive"))
                .child(text(11., 14., 700., "--text-feedback-positive").child(dc_intl::t("6cfuDj")))
        };
        let fiat_discount = resolved_variant.fiat_discount(nitro);
        let bundle_discount = resolved_variant
            .bundle_discount(nitro)
            .filter(|&(_, pct)| pct >= data::Product::MIN_DISCOUNT_PERCENT);
        let discount_source = (!orbs_only)
            .then(|| {
                fiat_discount.map(|(src, _)| src).or_else(|| {
                    (nitro && bundle_discount.is_some()).then_some(data::DiscountSource::Nitro)
                })
            })
            .flatten();
        let discount_badge = discount_source.map(|src| {
            let (glyph, tip_key) = match src {
                data::DiscountSource::Nitro => ("nitro_wheel", "MPFyJ5"),
                data::DiscountSource::ThirdParty => ("storefront_badge", "DePOcS"),
            };
            self.with_tip(
                format!("shop-modal-disc-{action_sku}"),
                crate::ui::tooltip::Tip::text(
                    dc_intl::t(tip_key),
                    crate::ui::tooltip::Side::Top,
                ),
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .child(icon(glyph, 16., "--text-strong")),
                cx,
            )
        });
        let pricing = div()
            .flex()
            .flex_col()
            .gap(px(13.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .h(px(20.))
                    .gap(px(4.))
                    .when(orbs_only, |row| {
                        let dim = !use_mode && orb_state != data::OrbButton::Ready;
                        row.w_full()
                            .justify_between()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .child(
                                        text(12., 16., 500., "--text-default")
                                            .when(dim, |label| label.opacity(0.5))
                                            .child(dc_intl::tr(
                                                if orb_state == data::OrbButton::NotRedeemable {
                                                    "Not available"
                                                } else {
                                                    "Using Orbs"
                                                },
                                            )),
                                    )
                                    .children(owned.then(make_owned_pill)),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(4.))
                                    .when(dim, |price| price.opacity(0.5))
                                    .child(icon("shop_orb_18", 20., "--text-default"))
                                    .child(
                                        text(16., 20., 600., "--text-default")
                                            .child(orb_amount.to_string()),
                                    ),
                            )
                    })
                    .when(!orbs_only, |row| {
                        let original = resolved_variant.original_price(nitro);
                        let dual_orb_side = (dual_orbs).then_some(orb_price.as_ref()).flatten().map(|orb_p| {
                            let orb_dim = !owned && orb_state != data::OrbButton::Ready;
                            div()
                                .flex()
                                .items_center()
                                .gap(px(4.))
                                .when(orb_dim, |el| el.opacity(0.5))
                                .child(icon("shop_orb_18", 18., "--text-default"))
                                .child(
                                    text(15., 20., 600., "--text-default")
                                        .child(orb_p.amount.to_string()),
                                )
                        });
                        row.w_full()
                            .justify_between()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .when_some(original, |left, orig| {
                                        left.child(super::cards::strikethrough_price(
                                            format!("shop-modal-orig-price-{action_sku}"),
                                            &orig.text(),
                                            14.,
                                            18.,
                                            500.,
                                        ))
                                    })
                                    .children(discount_badge)
                                    .child(
                                        text(16., 20., 600., "--text-strong").child(
                                            price
                                                .as_ref()
                                                .map(|price| price.text())
                                                .unwrap_or_default(),
                                        ),
                                    )
                                    .children(owned.then(make_owned_pill)),
                            )
                            .children(dual_orb_side)
                    }),
            )
            .children(nitro_price.map(|nitro_price| {
                let runs = dc_intl::format_runs("Sv8iic", &[("price", nitro_price.text().into())]);
                div()
                    .mt(px(-8.))
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .child(icon("shop_nitro_16", 16., "--interactive-text-default"))
                    .children(runs.into_iter().map(|(part, tag)| {
                        if tag.as_deref() == Some("subscribeNowHook") {
                            text(12., 16., 600., "--interactive-text-default")
                                .id("shop-modal-subscribe")
                                .underline()
                                .cursor_pointer()
                                .on_click(
                                    cx.listener(|this, _, _, cx| this.open_purchase(false, cx)),
                                )
                                .child(part)
                                .into_any_element()
                        } else {
                            text(12., 16., 500., "--interactive-text-default")
                                .child(part)
                                .into_any_element()
                        }
                    }))
            }))
            .child(
                div()
                    .flex()
                    .gap(px(8.))
                    .when(use_mode || price.is_some() || nitro_only_locked, |row| {
                        row.child(buy)
                    })
                    .when(show_gift, |row| row.child(gift)),
            )
            .when_some(orbs_btn, |col, btn| col.child(btn));
        let bundle_strip = (product.kind == data::KIND_BUNDLE && !product.items.is_empty())
            .then(|| self.shop_bundle_strip(product, slide, cx));
        // Module 784054: wrapped expanded variant swatch picker + active variant label in PDP.
        let variant_strip = self
            .shop_variant_swatches(product, true, None, true, cx)
            .map(|swatches| {
                let idx = self
                    .shop
                    .variant_hover
                    .as_ref()
                    .and_then(|(s, i)| (s == &product.sku_id).then_some(*i))
                    .or_else(|| self.shop.variant_selections.get(&product.sku_id).copied())
                    .unwrap_or(0)
                    .min(product.variants.len().saturating_sub(1));
                let active_label = product
                    .variants
                    .get(idx)
                    .map(|v| {
                        if v.purchased {
                            format!("{} · {}", v.variant_label, dc_intl::t("6cfuDj"))
                        } else {
                            v.variant_label.clone()
                        }
                    })
                    .unwrap_or_default();
                div()
                    .pt(px(8.))
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(swatches)
                    .when(!active_label.is_empty(), |col| {
                        col.child(text(12., 16., 500., "--text-muted").child(active_label))
                    })
            });
        let left = div()
            .parity("shop-modal-left")
            .relative()
            .flex_none()
            .w(px(330.))
            .h_full()
            .p(px(24.))
            .flex()
            .flex_col()
            .justify_between()
            .children(orbs_only.then(|| {
                div()
                    .absolute()
                    .top(px(0.))
                    .left(px(4.))
                    .child(orbs_badge())
            }))
            .child(
                div()
                    .flex_1()
                    .min_h(px(0.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .overflow_hidden()
                    .child(
                        div()
                            .size(px(260.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(left_preview),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(24.))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .child(
                                text(24., 32., 600., "--text-strong").child(product.name.clone()),
                            )
                            .child(
                                text(14., 18., 400., "--text-default")
                                    .child(self.shop_summary(product)),
                            )
                            .children(bundle_strip)
                            .children(variant_strip),
                    )
                    .child(pricing),
            );
        let pill_bg = gpui::Rgba {
            a: 0.72,
            ..color("--background-base-lowest")
        };
        let pill_hover = gpui::Rgba {
            a: 0.88,
            ..color("--background-base-lowest")
        };
        let close = |cx: &mut Context<Self>| {
            div()
                .id("shop-modal-close")
                .size(px(32.))
                .rounded(px(8.))
                .bg(pill_bg)
                .border_1()
                .border_color(color("--border-muted"))
                .hover(|s| s.bg(pill_hover))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .on_click(cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.shop.modal = None;
                    this.shop.checkout = None;
                    this.shop.fiat_checkout = None;
                    cx.notify();
                }))
                .child(icon("shop_close_16", 16., "--text-strong"))
        };
        let round = |id: &'static str, name: &'static str, tint: &'static str| {
            div()
                .id(id)
                .size(px(32.))
                .rounded(px(8.))
                .bg(pill_bg)
                .border_1()
                .border_color(color("--border-muted"))
                .hover(|s| s.bg(pill_hover))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .child(icon(name, 16., tint))
        };
        let heart = self.shop_item_wishlist_button(
            SharedString::from("shop-modal-heart"),
            action_sku.clone(),
            wished,
            false,
            None,
            true,
            cx,
        );
        // The share button copies the item's link and says so in a toast (module 760429: `Link Copied!`). The official
        // button opens the forward picker with this copy as one of its actions; that picker is not built.
        let share_sku = action_sku.clone();
        let share = round("shop-modal-share", "shop_share", "--text-strong").on_click(cx.listener(
            move |this, _, _, cx| {
                cx.stop_propagation();
                let link = data::share_link(&share_sku, this.shop.tab == super::Tab::Orbs);
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(link));
                this.show_success_toast(dc_intl::tr("Link Copied!").to_owned(), cx);
            },
        ));
        // Module 60831 `p`: the button carries the "Share" tooltip above it.
        let share = self.with_tip(
            "shop-modal-share-tip",
            crate::ui::tooltip::Tip::text(dc_intl::tr("Share"), crate::ui::tooltip::Side::Top),
            share,
            cx,
        );
        let current_user = self.stores.current_user.clone();
        if let Some(u) = current_user.as_ref() {
            let profile_key = format!("profile:{}", u.id);
            if !self.fetched.contains_key(&profile_key)
                && let Some(shop_prof) = self.fetched.get("shop:profile").cloned()
            {
                self.fetched.insert(profile_key.clone(), shop_prof);
            }
            if let Some(body) = self.fetched.get(&profile_key).cloned()
                && let Some((bk, burl)) = crate::ui::profile_art::banner_source(u.id, None, &body)
                && !self.images.contains_key(&bk)
            {
                self.want_image(bk, burl, cx);
            }
        }
        let display_name = current_user
            .as_ref()
            .and_then(|u| u.global_name.as_deref().filter(|s| !s.is_empty()))
            .map(str::to_owned)
            .or_else(|| current_user.as_ref().map(|u| u.username.clone()))
            .unwrap_or_default();
        let handle_name = current_user
            .as_ref()
            .map(|u| u.username.clone())
            .unwrap_or_default();
        let presence = if !self.stores.status.is_empty() {
            self.stores.status.clone()
        } else {
            current_user
                .as_ref()
                .map(|u| self.stores.status(u.id).to_owned())
                .unwrap_or_else(|| "online".to_owned())
        };
        let user_avatar = current_user
            .as_ref()
            .and_then(|u| self.shop_user_avatar_image(u, 160));
        let user_name = display_name.clone();
        let deco_id = (kind == data::KIND_AVATAR_DECORATION).then(|| {
            view.items
                .first()
                .map_or(view.sku_id.clone(), |item| item.sku_id.clone())
        });
        let profile_deco = deco_id.as_deref().and_then(|id| {
            self.shop_animated_media(
                &format!("shop-modal-profile-deco-{id}"),
                &item_animated(id),
                &item_static(id),
                true,
                (80. * 1.2, 80. * 1.2),
                0.,
                false,
                window,
                cx,
            )
        });
        let chat_deco = deco_id.as_deref().and_then(|id| {
            self.shop_animated_media(
                &format!("shop-modal-chat-deco-{id}"),
                &item_animated(id),
                &item_static(id),
                true,
                (32. * 1.2, 32. * 1.2),
                0.,
                false,
                window,
                cx,
            )
        });
        let deco_label = (kind == data::KIND_AVATAR_DECORATION)
            .then(|| {
                view.items
                    .first()
                    .map(|item| decoration_preview_label(&item.label))
            })
            .flatten();
        let avatar = |size: f32, art: Option<AnyElement>| {
            let inner: AnyElement = match user_avatar.clone() {
                Some(image) => img(image)
                    .size_full()
                    .rounded_full()
                    .object_fit(ObjectFit::Cover)
                    .into_any_element(),
                None => icon("sb_discord", size * 0.6, "--white").into_any_element(),
            };
            div()
                .relative()
                .size(px(size * 1.2))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .size(px(size))
                        .rounded_full()
                        .overflow_hidden()
                        .bg(color("--background-brand"))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(inner),
                )
                .children(art)
        };
        let badge_urls = data::profile_badge_urls(
            self.fetched
                .get("shop:profile")
                .unwrap_or(&serde_json::Value::Null),
        );
        let mut badge_art: Vec<std::sync::Arc<gpui::Image>> = badge_urls
            .iter()
            .filter_map(|url| self.shop_img_box(url, 32., 32.))
            .collect();
        let orb_badge_shown = product.sku_id == data::ORB_BADGE;
        if orb_badge_shown {
            badge_art.extend(self.shop_img_box(data::ORB_BADGE_PNG, 32., 32.));
        }
        let frame_art: Vec<_> = if kind == data::KIND_PROFILE_FRAME {
            view.items
                .first()
                .map(|item| {
                    item.layers
                        .iter()
                        .map(|layer| {
                            format!(
                                "https://cdn.discordapp.com/media/v1/collectibles-shop/{}/{layer}/static",
                                item.sku_id
                            )
                        })
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default()
                .iter()
                .filter_map(|url| self.shop_img_box(url, 302., 224.))
                .collect()
        } else {
            Vec::new()
        };
        let effect_sku = view
            .items
            .first()
            .and_then(|item| item.sku_id.parse::<u64>().ok())
            .or_else(|| view.sku_id.parse::<u64>().ok());
        let effect = (kind == data::KIND_PROFILE_EFFECT)
            .then_some(effect_sku)
            .flatten()
            .and_then(|sku| {
                let surface = crate::ui::profile_effects::Surface::shop_preview(302., true, true);
                self.profile_effect_layer(&format!("shop-modal-card-{sku}"), sku, surface, window, cx)
            });
        let palette = current_user
            .as_ref()
            .map(|u| self.profile_palette(u.id, None, false));
        let themed = palette.as_ref().is_some_and(|p| p.themed);
        let surface_top = palette
            .as_ref()
            .filter(|p| p.themed)
            .map(|p| p.top)
            .unwrap_or_else(|| color("--background-surface-high"));
        let surface_bottom = palette
            .as_ref()
            .filter(|p| p.themed)
            .map(|p| p.bottom)
            .unwrap_or(surface_top);
        let surface_overlay = palette
            .as_ref()
            .filter(|p| p.themed)
            .map(|p| p.overlay)
            .unwrap_or_else(|| gpui::hsla(0., 0., 0., 0.));
        let name_color: gpui::Hsla = palette
            .as_ref()
            .filter(|p| p.themed)
            .map(|p| p.token("--text-strong").into())
            .unwrap_or_else(|| color("--text-strong").into());
        let sub_color: gpui::Hsla = palette
            .as_ref()
            .filter(|p| p.themed)
            .map(|p| p.subtle)
            .unwrap_or_else(|| color("--text-strong").into());
        let banner_fill = current_user
            .as_ref()
            .map(|u| {
                if themed {
                    surface_top
                } else {
                    self.profile_banner_fill(u, None)
                }
            })
            .unwrap_or_else(|| color("--background-brand"));
        let banner_img = current_user
            .as_ref()
            .and_then(|u| self.profile_banner_image_in(u.id, None));
        let live_banner = current_user
            .as_ref()
            .and_then(|u| self.live_banner_in(u.id, None, 302., 105., cx));
        let cutout = |w: f32, h: f32, r: f32| {
            div()
                .w(px(w))
                .h(px(h))
                .rounded(px(r))
                .bg(surface_top)
                .overflow_hidden()
                .child(div().size_full().bg(surface_overlay))
        };
        let ring = |inner: AnyElement| {
            div()
                .size(px(92.))
                .rounded_full()
                .bg(surface_top)
                .child(
                    div()
                        .size_full()
                        .rounded_full()
                        .bg(surface_overlay)
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(inner),
                )
        };
        let status = div()
            .absolute()
            .left(px(66.))
            .top(px(66.))
            .size(px(24.))
            .rounded_full()
            .bg(surface_top)
            .child(
                div()
                    .size_full()
                    .rounded_full()
                    .bg(surface_overlay)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(match presence.as_str() {
                        "dnd" => div()
                            .size(px(16.))
                            .rounded_full()
                            .bg(color("--status-danger"))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(cutout(10., 3., 1.5)),
                        "idle" => div()
                            .relative()
                            .size(px(16.))
                            .rounded_full()
                            .bg(color("--status-warning"))
                            .child(div().absolute().top(px(1.)).left(px(1.)).child(cutout(8., 8., 4.))),
                        "offline" | "invisible" => div()
                            .size(px(16.))
                            .rounded_full()
                            .border(px(4.))
                            .border_color(color("--text-muted")),
                        _ => div()
                            .size(px(16.))
                            .rounded_full()
                            .bg(color("--status-positive")),
                    }),
            );
        let profile = div()
            .relative()
            .flex_none()
            .w(px(302.))
            .h(px(224.))
            .rounded(px(8.))
            .p(px(if themed { 2. } else { 0. }))
            .bg(linear_gradient(
                180.,
                linear_color_stop(surface_top, 0.),
                linear_color_stop(surface_bottom, 1.),
            ))
            .shadow(vec![BoxShadow {
                color: gpui::hsla(0., 0., 0., 0.35),
                offset: point(px(0.), px(8.)),
                blur_radius: px(20.),
                spread_radius: px(0.),
                inset: false,
            }])
            .child(
                div()
                    .relative()
                    .size_full()
                    .rounded(px(if themed { 6. } else { 8. }))
                    .overflow_hidden()
                    .when(!themed, |card| {
                        card.border_1().border_color(color("--border-subtle"))
                    })
                    .bg(surface_overlay)
                    .child(
                        div()
                            .h(px(105.))
                            .w_full()
                            .relative()
                            .overflow_hidden()
                            .bg(banner_fill)
                            .children(
                                banner_img
                                    .map(|image| img(image).size_full().object_fit(ObjectFit::Cover)),
                            )
                            .children(live_banner),
                    )
                    .child(
                        div()
                            .absolute()
                            .left(px(9.))
                            .top(px(54.))
                            .child(ring(
                                // Module 929283: "Avatar Decoration Preview: {label}".
                                div()
                                    .id("shop-modal-decoration-preview")
                                    .when_some(deco_label, |preview, label| preview.aria_label(label))
                                    .child(avatar(80., profile_deco))
                                    .into_any_element(),
                            ))
                            .child(status),
                    )
                    .child(
                        div()
                            .absolute()
                            .left(px(15.))
                            .top(px(161.))
                            .flex()
                            .flex_col()
                            .child(
                                text(20., 24., 700., "--text-strong")
                                    .text_color(name_color)
                                    .child(display_name.clone()),
                            )
                            .child(div().h(px(3.)))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.))
                                    .child(
                                        text(14., 18., 500., "--text-strong")
                                            .text_color(sub_color)
                                            .child(handle_name),
                                    )
                                    .children((!badge_art.is_empty()).then(|| {
                                        div()
                                            .h(px(22.))
                                            .px(px(3.))
                                            .rounded(px(6.))
                                            .bg(color("--background-mod-subtle"))
                                            .flex()
                                            .items_center()
                                            .gap(px(2.))
                                            .children(badge_art.into_iter().map(|art| {
                                                img(art)
                                                    .size(px(20.))
                                                    .object_fit(ObjectFit::Contain)
                                            }))
                                    })),
                            ),
                    )
                    .children(effect)
                    .children(frame_art.into_iter().map(|art| {
                        img(art)
                            .absolute()
                            .top_0()
                            .left_0()
                            .size_full()
                            .object_fit(ObjectFit::Cover)
                    })),
            );
        let chat_shown = kind == data::KIND_AVATAR_DECORATION;
        let now = chrono::Local::now();
        let chat_time = crate::ui::timestamps::header_time(now, now);
        let chat = chat_shown.then(|| {
            div()
                .relative()
                .top(px(-38.))
                .ml(px(42.))
                .flex_none()
                .w(px(322.))
                .h(px(132.))
                .rounded(px(8.))
                .border_1()
                .border_color(color("--border-subtle"))
                .bg(color("--background-base-low"))
                .shadow(vec![BoxShadow {
                    color: gpui::hsla(0., 0., 0., 0.35),
                    offset: point(px(0.), px(8.)),
                    blur_radius: px(20.),
                    spread_radius: px(0.),
                    inset: false,
                }])
                .p(px(16.))
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(
                    div()
                        .flex()
                        .gap(px(12.))
                        .child(avatar(32., chat_deco))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .child(
                                    div()
                                        .flex()
                                        .gap(px(8.))
                                        .items_baseline()
                                        .child(
                                            text(16., 22., 500., "--text-strong")
                                                .child(display_name),
                                        )
                                        .child(text(12., 16., 500., "--text-muted").child(chat_time)),
                                )
                                .child(
                                    text(16., 22., 400., "--text-default")
                                        .child(dc_intl::tr("Look at my beautiful decoration")),
                                ),
                        ),
                )
                .child(
                    div()
                        .h(px(40.))
                        .rounded(px(8.))
                        .bg(color("--background-mod-subtle"))
                        .px(px(8.))
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(icon("shop_mock_plus", 24., "--interactive-text-default"))
                        .child(icon("shop_mock_emoji", 24., "--interactive-text-default")),
                )
        });
        let external = product.kind == data::KIND_EXTERNAL;
        let centre = if external && !orb_badge_shown && data::is_fractional_nitro(&product.sku_id) {
            self.shop_nitro_perks().into_any_element()
        } else if external && !orb_badge_shown {
            self.shop_external_preview(product).into_any_element()
        } else if kind == data::KIND_NAMEPLATE {
            self.shop_nameplate_pane(&view, &user_name, window, cx)
                .into_any_element()
        } else {
            div()
                .flex()
                .flex_col()
                .w(px(if chat_shown { 344. } else { 302. }))
                .child(profile)
                .children(chat)
                .into_any_element()
        };
        let collection_name = collection_info
            .as_ref()
            .map(|(_, name)| name.clone())
            .unwrap_or_else(|| dc_intl::tr("Shop").to_owned());
        let content_h = modal_height.max(608.);
        let bundle_chevrons = (resolved_variant.kind == data::KIND_BUNDLE
            && resolved_variant.items.len() > 1)
            .then(|| {
                let count = resolved_variant.items.len();
                let chevron = |id: &'static str,
                               glyph: &'static str,
                               delta: usize,
                               cx: &mut Context<Self>| {
                    div()
                        .id(id)
                        .size(px(32.))
                        .rounded_full()
                        .bg(color("--background-base-lower"))
                        .border_1()
                        .border_color(color("--border-subtle"))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .hover(|s| s.bg(color("--background-mod-subtle")))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.shop.bundle_slide = (this.shop.bundle_slide + delta) % count;
                            cx.notify();
                        }))
                        .child(icon(glyph, 16., "--text-strong"))
                };
                div()
                    .absolute()
                    .left(px(16.))
                    .right(px(16.))
                    .top(px(content_h * 0.5 - 16.))
                    .flex()
                    .justify_between()
                    .child(chevron(
                        "shop-modal-bundle-prev",
                        "shop_arrow_left",
                        count - 1,
                        cx,
                    ))
                    .child(chevron(
                        "shop-modal-bundle-next",
                        "shop_arrow_right",
                        1,
                        cx,
                    ))
            });
        let right = div()
            .parity("shop-modal-preview")
            .relative()
            .flex_1()
            .min_w(px(0.))
            .h_full()
            .overflow_hidden()
            .bg(color("--background-surface-highest"))
            .children(banner.map(|banner| {
                img(banner)
                    .absolute()
                    .inset_0()
                    .size_full()
                    .object_fit(ObjectFit::Cover)
            }))
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .child(centre),
            )
            .child(
                div()
                    .id("shop-modal-collection-pill")
                    .absolute()
                    .top(px(16.))
                    .left(px(16.))
                    .h(px(32.))
                    .px(px(12.))
                    .rounded(px(8.))
                    .bg(pill_bg)
                    .border_1()
                    .border_color(color("--border-muted"))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .when_some(collection_info, |pill, (cat_id, _)| {
                        pill.cursor_pointer()
                            .hover(|s| s.bg(pill_hover))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.shop.modal = None;
                                this.shop.checkout = None;
                                this.shop.fiat_checkout = None;
                                this.shop_open_collection(&cat_id, cx);
                            }))
                    })
                    .child(icon("shop_collection_16", 16., "--text-strong"))
                    .child(text(14., 18., 600., "--text-strong").child(collection_name)),
            )
            .child(
                div()
                    .absolute()
                    .top(px(16.))
                    .right(px(16.))
                    .flex()
                    .gap(px(10.))
                    .child(heart)
                    .child(share)
                    .child(close(cx)),
            )
            .children(bundle_chevrons);
        let content = div()
            .w_full()
            .h(px(content_h))
            .flex()
            .child(left)
            .child(right);
        let handle = self.shop.modal_scroll.clone();
        div()
            .relative()
            .size_full()
            .child(
                div()
                    .id("shop-modal-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&handle)
                    .child(content),
            )
            .child(crate::ui::settings::auto_scrollbar(handle))
            .into_any_element()
    }

    /// The bundle's contents (`bundleContents_Sy_obt`): a row of 48px thumbnails with the selected one outlined, then the
    /// selected item's name and type.
    fn shop_bundle_strip(
        &mut self,
        product: &Product,
        selected: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut row = div().flex().flex_row().flex_wrap().gap(px(10.));
        for (at, item) in product.items.iter().enumerate() {
            let inset = matches!(
                item.kind,
                data::KIND_AVATAR_DECORATION | data::KIND_PROFILE_FRAME
            );
            let url = match (&item.thumbnail, item.kind) {
                (Some(thumb), data::KIND_PROFILE_EFFECT) => thumb.clone(),
                _ => item_static(&item.sku_id),
            };
            let art = self.shop_img_box(&url, 48., 48.);
            let on = at == selected;
            row = row.child(
                div()
                    .id(SharedString::from(format!("shop-bundle-item-{at}")))
                    .relative()
                    .size(px(48.))
                    .flex_none()
                    .rounded(px(8.))
                    .overflow_hidden()
                    .bg(color("--background-mod-subtle"))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.shop.bundle_slide = at;
                        cx.notify();
                    }))
                    .children(art.map(|art| {
                        img(art)
                            .size(px(48. * if inset { 0.75 } else { 0.93 }))
                            .object_fit(ObjectFit::Contain)
                    }))
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .rounded(px(8.))
                            .border_2()
                            .border_color(if on {
                                color("--border-focus")
                            } else {
                                gpui::rgba(0x00000000)
                            }),
                    ),
            );
        }
        let active = product.items.get(selected);
        let name = product
            .bundled
            .get(selected)
            .map(|part| part.name.clone())
            .or_else(|| active.map(|item| item.label.clone()))
            .unwrap_or_default();
        let kind = active.and_then(|item| data::item_type_label(item.kind));
        div()
            .parity("shop-bundle-contents")
            .flex()
            .flex_col()
            .gap(px(8.))
            .pt(px(12.))
            .child(row)
            .child(
                div()
                    .flex()
                    .items_baseline()
                    .min_w(px(0.))
                    .child(text(14., 18., 500., "--text-default").child(name))
                    .children(kind.map(|kind| {
                        text(14., 18., 500., "--text-muted").child(format!(" - {kind}"))
                    })),
            )
            .into_any_element()
    }

    /// Loads the CDN avatar (or Discord default embed avatar) for `user` at `side` logical pixels.
    pub(super) fn shop_user_avatar_image(
        &mut self,
        user: &dc_state::User,
        side: u32,
    ) -> Option<std::sync::Arc<gpui::Image>> {
        let url = match user.avatar.as_deref() {
            Some(hash) => crate::ui::cdn::user_avatar(user.id, hash, side, false),
            None => format!(
                "https://cdn.discordapp.com/embed/avatars/{}.png",
                user.default_avatar_index()
            ),
        };
        self.shop_img_box(&url, side as f32, side as f32)
    }

    /// The nameplate's right pane (`eB` of module 355735): a member list of five other members with the shopper's own
    /// row, wearing the nameplate, among them.
    fn shop_nameplate_pane(
        &mut self,
        view: &Product,
        user: &str,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let plate = view
            .items
            .first()
            .map_or(view.sku_id.clone(), |item| item.sku_id.clone());
        let art = self.shop_animated_media(
            &format!("shop-modal-plate-{plate}"),
            &item_animated(&plate),
            &item_static(&plate),
            true,
            (224., 42.),
            8.,
            true,
            window,
            cx,
        );
        // Module 872200 on the shopper's row (`role: img`).
        let plate_label =
            nameplate_preview_label(view.items.first().map(|item| item.label.as_str()));
        let user_avatar = self
            .stores
            .current_user
            .clone()
            .and_then(|u| self.shop_user_avatar_image(&u, 64));
        let member = |name: &str, tint: &'static str| {
            div()
                .h(px(42.))
                .px(px(8.))
                .flex()
                .items_center()
                .gap(px(12.))
                .child(
                    div()
                        .size(px(32.))
                        .flex_none()
                        .rounded_full()
                        .bg(color("--background-mod-strong")),
                )
                .child(text(16., 20., 500., tint).child(name.to_owned()))
        };
        let group = |label: &str| {
            div()
                .mt(px(24.))
                .mb(px(4.))
                .pl(px(16.))
                .child(text(12., 16., 500., "--channels-default").child(label.to_owned()))
        };
        let avatar_dot: AnyElement = match user_avatar {
            Some(image) => img(image)
                .size_full()
                .rounded_full()
                .object_fit(ObjectFit::Cover)
                .into_any_element(),
            None => icon("sb_discord", 20., "--white").into_any_element(),
        };
        let own = div()
            .id("shop-nameplate-preview")
            .aria_label(plate_label)
            .relative()
            .h(px(42.))
            .mx(px(8.))
            .rounded(px(8.))
            .overflow_hidden()
            .children(art)
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .px(px(8.))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(
                        div()
                            .size(px(32.))
                            .flex_none()
                            .rounded_full()
                            .overflow_hidden()
                            .bg(color("--background-brand"))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(avatar_dot),
                    )
                    .child(text(16., 20., 500., "--text-strong").child(user.to_owned())),
            );
        div()
            .parity("shop-nameplate-pane")
            .w(px(240.))
            .py(px(8.))
            .rounded(px(8.))
            .bg(color("--background-surface-high"))
            .child(member("Mallow", "--role-sky-blue"))
            .child(group("Admins - 3"))
            .child(member("Phibi", "--role-magenta"))
            .child(own)
            .child(member("Locke", "--role-magenta"))
            .child(group("Online - 12"))
            .child(member("Boom", "--role-light-green"))
            .child(member("Cherry", "--role-light-green"))
    }

    /// Single `260px`-wide `large` nameplate row centered inside `.leftPreviewSlot` (module 844821 `eo`), preventing
    /// the older `296px` preview from clipping against the vertical divider, with a `50px` bottom fade.
    fn shop_modal_nameplate_left_preview(
        &mut self,
        view: &Product,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let item = view.items.first();
        let plate_id = item.map_or(view.sku_id.as_str(), |item| item.sku_id.as_str());
        let palette = item.map(|item| item.palette.as_str()).unwrap_or_default();
        let plate_label = nameplate_preview_label(item.map(|item| item.label.as_str()));
        // `.density-*` heights for `large` nameplate preview: compact 48, default 52, cozy 58.
        let plate_height = [48., 52., 58.][self.pref_index("appearance_ui_density", 1).min(2)];
        let light = crate::ui::theme() == dc_tokens::Theme::Light;
        let grad = nameplate_palette_gradient(palette, light, true);
        let art = self.shop_animated_media(
            &format!("shop-modal-left-plate-{plate_id}"),
            &item_animated(plate_id),
            &item_static(plate_id),
            true,
            (260., plate_height),
            8.,
            true,
            window,
            cx,
        );
        let current = self.stores.current_user.clone();
        let display_name = current
            .as_ref()
            .map(|u| u.display_name().to_owned())
            .unwrap_or_else(|| "Wumpus".to_owned());
        let avatar_img = current
            .as_ref()
            .and_then(|u| self.shop_user_avatar_image(u, 80));
        let avatar: AnyElement = match avatar_img {
            Some(image) => img(image)
                .size_full()
                .rounded_full()
                .object_fit(ObjectFit::Cover)
                .into_any_element(),
            None => icon("sb_discord", 24., "--white").into_any_element(),
        };
        let fade_color = color("--background-surface-high");
        div()
            .relative()
            .size(px(260.))
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .id(SharedString::from(format!(
                        "shop-modal-left-plate-row-{plate_id}"
                    )))
                    .aria_label(plate_label)
                    .relative()
                    .w(px(260.))
                    .h(px(plate_height))
                    .rounded(px(8.))
                    .overflow_hidden()
                    .bg(color("--background-surface-high"))
                    .when_some(grad, |el, bg| el.bg(bg))
                    .children(art)
                    .child(
                        div()
                            .absolute()
                            .top_0()
                            .bottom_0()
                            .left(px(10.))
                            .right(px(38.))
                            .flex()
                            .items_center()
                            .gap(px(12.))
                            .child(
                                div()
                                    .size(px(40.))
                                    .flex_none()
                                    .rounded_full()
                                    .overflow_hidden()
                                    .bg(color("--background-brand"))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(avatar),
                            )
                            .child(
                                text(16., 20., 500., "--text-strong")
                                    .min_w(px(0.))
                                    .truncate()
                                    .child(display_name),
                            ),
                    ),
            )
            .child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom_0()
                    .h(px(50.))
                    .bg(linear_gradient(
                        180.,
                        linear_color_stop(gpui::Rgba { a: 0., ..fade_color }, 0.),
                        linear_color_stop(gpui::Rgba { a: 0.72, ..fade_color }, 1.),
                    )),
            )
            .into_any_element()
    }

    /// The Nitro credit's right pane (`eW` of module 355735): the Nitro artwork, the wordmark and the perks.
    fn shop_nitro_perks(&mut self) -> impl IntoElement {
        let header = self.shop_img_box(
            "https://cdn.discordapp.com/assets/content/81644099db353c3ea7cefa334f8d298d06b768a68a349de663d2151fd01eddc7.png",
            211.,
            157.,
        );
        div()
            .parity("shop-nitro-perks")
            .p(px(24.))
            .rounded(px(16.))
            .bg(gpui::linear_gradient(
                180.,
                gpui::linear_color_stop(gpui::rgb(0x000000), 0.),
                gpui::linear_color_stop(gpui::rgb(0x36266d), 1.),
            ))
            .flex()
            .flex_col()
            .child(
                div()
                    .w(px(211.))
                    .h(px(157.))
                    .mb(px(24.))
                    .children(header.map(|art| img(art).size_full().object_fit(ObjectFit::Cover))),
            )
            .child(icon("shop_nitro_wordmark", 106., "--white"))
            .child(div().mt(px(16.)).flex().flex_col().gap(px(10.)).children(
                data::NITRO_PERKS.iter().map(|perk| {
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(icon("checkbox_check", 16., "--white"))
                        .child(text(14., 18., 500., "--text-overlay-light").child(*perk))
                }),
            ))
    }

    /// The right pane of an external product that has no mock (`externalProductProfilePreview`): its art, 350px wide.
    fn shop_external_preview(&mut self, product: &Product) -> impl IntoElement {
        let art = data::external_art_url(&product.sku_id)
            .and_then(|url| self.shop_img_box(&url, 350., 252.));
        div()
            .w(px(350.))
            .h(px(252.))
            .flex()
            .items_center()
            .justify_center()
            .children(art.map(|art| img(art).size_full().object_fit(ObjectFit::Contain)))
    }

    /// The summary line (`Z` of module 355735): see `data::product_summary`.
    fn shop_summary(&self, product: &Product) -> String {
        data::product_summary(product)
    }

    /// Renders the Orbs claim checkout modal; fiat Buy/Gift checkout is handled by `shop_fiat_checkout_modal`.
    fn shop_checkout(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let checkout = self.shop.checkout.clone()?;
        if !checkout.orbs {
            return None;
        }
        let product = self.shop_product(&checkout.sku)?;
        if checkout.stage == ClaimStage::Done {
            return Some(self.shop_collected(&product, checkout.consumed, window, cx));
        }
        Some(self.shop_orb_checkout(&product, checkout.stage, window, cx))
    }

    /// The Orbs "Review" step of the unified checkout (`ORB_CHECKOUT`, module 141393 `sc`): the "Checkout" header, the
    /// critical notice of a failed claim, the item with its Orbs price, the "Payment method" field holding the
    /// "Orbs Balance" row, the legal text and the "Claim with Orbs" button. Without enough Orbs the button is
    /// disabled and its tooltip says "Not enough Orbs.".
    fn shop_orb_checkout(
        &mut self,
        product: &Product,
        stage: ClaimStage,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let state = self.shop_orb_state(product);
        let error = self.shop.checkout.as_ref().and_then(|open| open.error);
        let price = product
            .orb_price(self.shop_has_nitro())
            .map(|price| price.amount)
            .unwrap_or_default();
        let balance = self.shop.balance.unwrap_or_default();
        let blocked = state != data::OrbButton::Ready;
        let working = stage == ClaimStage::Working;
        let art = match data::external_art_url(&product.sku_id) {
            Some(url) => {
                let art = self.shop_img_box(&url, 64., 64.);
                div()
                    .size_full()
                    .children(art.map(|art| img(art).size_full().object_fit(ObjectFit::Contain)))
                    .into_any_element()
            }
            None => self.shop_preview(product, "orb-checkout", 64., false, false, window, cx),
        };
        let summary = self.shop_summary(product);
        let notice = error.map(|message| {
            div()
                .flex()
                .items_start()
                .gap(px(8.))
                .p(px(12.))
                .rounded(px(4.))
                .bg(color("--background-feedback-mod-critical"))
                .border_1()
                .border_color(color("--inlinenotice-border-critical"))
                .child(icon("shop_circle_error", 16., "--icon-feedback-critical"))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .child(text(14., 18., 400., "--text-strong").child(message)),
                )
        });
        let claim = div()
            .id("shop-orb-claim")
            .parity("shop-orb-claim")
            .h(px(40.))
            .px(px(16.))
            .rounded(px(8.))
            .bg(color("--background-brand"))
            .flex()
            .items_center()
            .justify_center()
            .when(blocked || working, |button| {
                button.opacity(0.5).cursor_not_allowed()
            })
            .when(!blocked && !working, |button| {
                button
                    .cursor_pointer()
                    .hover(|button| button.bg(color("--brand-560")))
                    .on_click(cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        this.shop_claim_orbs(cx);
                    }))
            })
            .child(text(16., 20., 500., "--white").child(dc_intl::tr("Claim with Orbs")));
        let claim = match state.checkout_tip().filter(|_| !working) {
            Some(tip) => self
                .with_tip(
                    "shop-orb-claim-tip",
                    crate::ui::tooltip::Tip::text(tip, crate::ui::tooltip::Side::Top),
                    claim,
                    cx,
                )
                .into_any_element(),
            None => claim.into_any_element(),
        };
        let close = div()
            .id("shop-checkout-close")
            .size(px(24.))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .on_click(cx.listener(|this, _, _, cx| {
                cx.stop_propagation();
                this.shop.checkout = None;
                cx.notify();
            }))
            .child(icon("close", 24., "--interactive-icon-default"));
        let item = div()
            .flex()
            .items_center()
            .gap(px(12.))
            .child(
                div()
                    .relative()
                    .flex_none()
                    .size(px(64.))
                    .rounded(px(8.))
                    .overflow_hidden()
                    .bg(color("--background-mod-subtle"))
                    .child(div().absolute().inset_0().child(art)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .flex()
                    .flex_col()
                    .child(text(16., 22., 400., "--text-default").child(product.name.clone()))
                    .child(text(14., 18., 400., "--text-muted").child(summary)),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .child(icon("shop_orb_18", 16., "--text-default"))
                    .child(text(16., 22., 500., "--text-default").child(price.to_string())),
            );
        let method = div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(text(14., 18., 600., "--text-strong").child(dc_intl::tr("Payment method")))
            .child(
                div()
                    .px(px(12.))
                    .py(px(18.))
                    .rounded(px(8.))
                    .bg(color("--background-mod-subtle"))
                    .border_1()
                    .border_color(color("--border-subtle"))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(text(16., 20., 400., "--text-default").child(dc_intl::tr("Orbs Balance")))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .child(icon("shop_orb_18", 16., "--icon-subtle"))
                            .child(
                                text(16., 20., 400., "--text-default").child(balance.to_string()),
                            ),
                    ),
            );
        let earn_more = (state == data::OrbButton::NotEnough && !working).then(|| {
            div()
                .id("shop-orb-earn-more")
                .h(px(40.))
                .px(px(16.))
                .rounded(px(8.))
                .bg(color("--control-secondary-background-default"))
                .hover(|s| s.bg(color("--control-secondary-background-hover")))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .on_click(cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.shop.checkout = None;
                    this.shop.fiat_checkout = None;
                    this.shop.modal = None;
                    this.open_quests(cx);
                    cx.notify();
                }))
                .child(text(16., 20., 500., "--text-strong").child(dc_intl::t("H57f41")))
        });
        let panel = div()
            .id("shop-checkout")
            .parity("shop-checkout")
            .occlude()
            .w(px(480.))
            .rounded(px(8.))
            .bg(color("--modal-background"))
            .flex()
            .flex_col()
            .pt(px(8.))
            .pb(px(16.))
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .px(px(24.))
                    .pt(px(16.))
                    .pb(px(8.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(text(20., 24., 600., "--text-strong").child(dc_intl::tr("Checkout")))
                    .child(close),
            )
            .child(
                div()
                    .px(px(24.))
                    .flex()
                    .flex_col()
                    .gap(px(24.))
                    .children(notice)
                    .child(item)
                    .child(method)
                    .child(text(12., 16., 400., "--text-muted").child(data::ORB_LEGAL)),
            )
            .child(
                div()
                    .px(px(24.))
                    .pt(px(16.))
                    .pb(px(8.))
                    .flex()
                    .justify_end()
                    .gap(px(8.))
                    .children(earn_more)
                    .child(claim),
            );
        let pose = crate::ui::motion::modal_pose("shop-checkout");
        div()
            .id("shop-checkout-layer")
            .occlude()
            .absolute()
            .inset_0()
            .bg(pose.dim(color("--background-scrim")))
            .flex()
            .items_center()
            .justify_center()
            .on_click(cx.listener(|this, _, _, cx| {
                cx.stop_propagation();
                this.shop.checkout = None;
                cx.notify();
            }))
            .child(panel.posed(pose))
            .into_any_element()
    }

    /// What a button of the celebration modal does (`aG` of module 184264): every button but "Use Now" closes the
    /// modal first, then goes where its label says.
    pub(super) fn shop_collected_act(
        &mut self,
        action: data::CollectedAction,
        product: &Product,
        cx: &mut Context<Self>,
    ) {
        use data::CollectedAction::*;
        if action == UseNow {
            // The writes go out one after the other; the toast and the close wait for the last answer.
            let writes = data::use_now_writes(product);
            let last = writes.len().saturating_sub(1);
            for (index, write) in writes.into_iter().enumerate() {
                let _ = self.requests.send(crate::net::Request::Rest {
                    key: (index == last)
                        .then(|| format!("{}usenow:{}", super::FETCH_PREFIX, product.sku_id)),
                    method: write.method,
                    route: write.route,
                    body: Some(write.body),
                });
            }
            return;
        }
        self.shop.checkout = None;
        self.shop.fiat_checkout = None;
        self.shop.modal = None;
        match action {
            Close | UseNow => {}
            EarnMoreOrbs => self.open_quests(cx),
            ViewBadge => {
                if self.status_popout.is_none() {
                    self.toggle_status_popout(cx);
                }
            }
            ExplorePerks => self.open_nitro(cx),
            ViewCredits => self.open_settings_page("subscriptions", cx),
            EditProfile => self.open_profile_editor(cx),
        }
        cx.notify();
    }

    /// The answer to "Use Now": the toast of module 450481 and the modal closing, or the modal closing alone.
    pub(super) fn shop_use_now_answered(
        &mut self,
        key: &str,
        body: &serde_json::Value,
        cx: &mut Context<Self>,
    ) {
        let sku = key
            .trim_start_matches(super::FETCH_PREFIX)
            .trim_start_matches("usenow:");
        if body["ok"] == true
            && let Some(product) = self.shop_product(sku)
        {
            let text = data::use_now_toast(&product);
            self.show_success_toast(text.to_owned(), cx);
        }
        self.shop.checkout = None;
        self.shop.fiat_checkout = None;
        self.shop.modal = None;
        cx.notify();
    }

    /// The celebration modal after a claim (`COLLECTIBLES_COLLECTED_MODAL`, modules 393870 and 328064): the
    /// item, a title, the line under it and the buttons. The product modal closes behind it.
    pub(super) fn shop_collected(
        &mut self,
        product: &Product,
        consumed: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let copy = data::collected_copy(product, consumed);
        let shown_product = product.clone();
        let button = |id: &'static str,
                      label: &'static str,
                      primary: bool,
                      action: data::CollectedAction,
                      cx: &mut Context<Self>| {
            let product = shown_product.clone();
            let (base, hover) = if primary {
                ("--background-brand", "--brand-560")
            } else {
                (
                    "--control-secondary-background-default",
                    "--control-secondary-background-hover",
                )
            };
            div()
                .id(id)
                .h(px(40.))
                .px(px(16.))
                .rounded(px(8.))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .bg(color(base))
                .hover(move |button| button.bg(color(hover)))
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.shop_collected_act(action, &product, cx);
                }))
                .child(text(16., 20., 500., "--white").child(label))
        };
        let actions: Vec<AnyElement> = copy
            .buttons
            .iter()
            .map(|(label, primary, action)| {
                let id = if *primary {
                    "shop-collected-primary"
                } else {
                    "shop-collected-secondary"
                };
                button(id, label, *primary, *action, cx).into_any_element()
            })
            .collect();
        let wide = matches!(
            product.kind,
            data::KIND_NAMEPLATE | data::KIND_AVATAR_DECORATION | data::KIND_BUNDLE
        );
        let height = if wide { 162. } else { 192. };
        let art = self.shop_preview(product, "collected", 288., false, true, window, cx);
        let panel = div()
            .id("shop-collected")
            .parity("shop-collected")
            .occlude()
            .w(px(480.))
            .rounded(px(8.))
            .overflow_hidden()
            .bg(color("--modal-background"))
            .flex()
            .flex_col()
            .pt(px(8.))
            .pb(px(16.))
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .relative()
                    .px(px(32.))
                    .pt(px(16.))
                    .pb(px(16.))
                    .flex()
                    .flex_col()
                    .items_center()
                    .child(div().absolute().top_0().left_0().right_0().h_full().bg(
                        gpui::linear_gradient(
                            90.,
                            gpui::linear_color_stop(gpui::rgba(0xa157f273), 0.),
                            gpui::linear_color_stop(gpui::rgba(0x3d168a73), 1.),
                        ),
                    ))
                    .child(div().absolute().top_0().left_0().right_0().h_full().bg(
                        gpui::linear_gradient(
                            180.,
                            gpui::linear_color_stop(gpui::rgba(0x00000000), 0.),
                            gpui::linear_color_stop(color("--modal-background"), 1.),
                        ),
                    ))
                    .child(
                        div()
                            .relative()
                            .pt(px(20.))
                            .pb(px(16.))
                            .w_full()
                            .flex()
                            .justify_center()
                            .child(
                                div()
                                    .relative()
                                    .w(px(288.))
                                    .h(px(height))
                                    .overflow_hidden()
                                    .child(div().absolute().inset_0().child(art)),
                            ),
                    )
                    .child(
                        div()
                            .relative()
                            .text_center()
                            .child(text(24., 30., 600., "--text-strong").child(copy.title)),
                    )
                    .child(
                        div()
                            .relative()
                            .mt(px(8.))
                            .text_center()
                            .child(text(16., 20., 400., "--text-subtle").child(copy.subtitle)),
                    ),
            )
            .child(
                div()
                    .px(px(32.))
                    .pt(px(16.))
                    .pb(px(16.))
                    .flex()
                    .justify_end()
                    .gap(px(8.))
                    .children(actions),
            );
        let pose = crate::ui::motion::modal_pose("shop-collected");
        div()
            .id("shop-collected-layer")
            .occlude()
            .absolute()
            .inset_0()
            .bg(pose.dim(color("--background-scrim")))
            .flex()
            .items_center()
            .justify_center()
            .on_click(cx.listener(|this, _, _, cx| {
                cx.stop_propagation();
                this.shop.checkout = None;
                this.shop.fiat_checkout = None;
                this.shop.modal = None;
                cx.notify();
            }))
            .child(panel.posed(pose))
            .into_any_element()
    }
}

/// Orbs redemption gate state for Social Layer Storefront PDP (module 112423 `ei`, `eG`, `eq`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)]
pub(crate) enum OrbsGate {
    Hidden,
    CanCheckout,
    NotEnoughOrbs,
    NeedsNitro,
}

/// Formats the primary Orbs CTA label for module 112423 (`ei`: "Earn More Orbs" / "Redeem for {orbPrice}").
#[allow(dead_code)]
pub(crate) fn pdp_orbs_cta(gate: OrbsGate, orb_price: Option<u64>) -> Option<String> {
    let price = orb_price?;
    match gate {
        OrbsGate::Hidden => None,
        OrbsGate::NotEnoughOrbs => Some(dc_intl::t("H57f41").to_owned()),
        OrbsGate::CanCheckout | OrbsGate::NeedsNitro => {
            let formatted: String = dc_intl::format_runs(
                "lOtBOI",
                &[
                    ("orbPrice", (price as i64).into()),
                    ("orbIconHook", "".into()),
                ],
            )
            .into_iter()
            .map(|(text, _)| text)
            .collect();
            Some(formatted)
        }
    }
}

/// Formats the fiat Buy button label for module 112423 (`eq`: "Buy for {priceString}" or "Buy Now").
#[allow(dead_code)]
pub(crate) fn pdp_buy_label(price: Option<&str>) -> String {
    match price {
        Some(p) if !p.is_empty() => dc_intl::t!("YkXGyY", priceString = p),
        _ => dc_intl::t("boqtTA").to_owned(),
    }
}

/// Storefront PDP static labels (module 112423 `el`, `eL`, `eq`, `e$`).
#[allow(dead_code)]
pub(crate) fn pdp_labels(
    muted: bool,
) -> (
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    &'static str,
) {
    (
        dc_intl::t("U7DAV9"), // Included in bundle
        dc_intl::t("pj0XBN"), // Get Nitro
        dc_intl::t("QAZA5f"), // Gift Item
        dc_intl::t("+v/1Dk"), // Go to Shop
        dc_intl::t("Ej3B3Y"), // Share Link
        if muted {
            dc_intl::t("YqAjXy") // Unmute
        } else {
            dc_intl::t("w4m945") // Mute
        },
    )
}

/// Module 325802 (`4guu7-`): `"Promo"` (`nb5PC/`) offer-eligibility pill badge (`expressive` in PDP
/// modal `355735`, `inverted` on featured marketing tiles `196231`) with tooltip `cNtuKF` (`"Item is eligible for offer: {offerName}"`).
pub(crate) fn promo_offer_tooltip(offer_name: &str) -> String {
    dc_intl::format("cNtuKF", &[("offerName", offer_name.into())])
}

#[allow(dead_code)]
pub(crate) fn promo_offer_badge(
    id: impl Into<SharedString>,
    offer_name: &str,
    inverted: bool,
) -> AnyElement {
    let tip = promo_offer_tooltip(offer_name);
    let (bg, border, text_tok) = if inverted {
        ("--white", "--border-muted", "--background-base-lowest")
    } else {
        ("--brand-500", "--brand-500", "--white")
    };
    div()
        .id(id.into())
        .aria_label(SharedString::from(tip))
        .px(px(8.))
        .py(px(2.))
        .rounded_full()
        .bg(color(bg))
        .border_1()
        .border_color(color(border))
        .flex()
        .items_center()
        .gap(px(4.))
        .text_size(px(11.))
        .line_height(px(16.))
        .font_weight(gpui::FontWeight(600.))
        .text_color(color(text_tok))
        .child(dc_intl::t("nb5PC/"))
        .into_any_element()
}

#[cfg(test)]
mod storefront_pdp_tests {
    use super::*;

    #[test]
    fn all_112423_shop_orbs_and_pdp_strings_resolve() {
        for key in [
            "U7DAV9", "H57f41", "lOtBOI", "pj0XBN", "YkXGyY", "boqtTA", "QAZA5f", "35vxnc",
            "IqlPbQ", "RWouSQ", "+v/1Dk", "Ej3B3Y", "YqAjXy", "w4m945", "cpT0Cq",
        ] {
            assert!(
                dc_intl::has_key(key),
                "missing en-US key {key} in shop/modal 112423"
            );
        }
        assert_eq!(
            pdp_orbs_cta(OrbsGate::NotEnoughOrbs, Some(1500)).as_deref(),
            Some("Earn More Orbs")
        );
        assert!(
            pdp_orbs_cta(OrbsGate::CanCheckout, Some(1500))
                .unwrap()
                .contains("1,500")
                || pdp_orbs_cta(OrbsGate::CanCheckout, Some(1500))
                    .unwrap()
                    .contains("1500")
        );
        assert_eq!(pdp_orbs_cta(OrbsGate::Hidden, Some(1500)), None);
        assert_eq!(pdp_buy_label(Some("$4.99")), "Buy for $4.99");
        assert_eq!(pdp_buy_label(None), "Buy Now");
        let (bundle, nitro, gift, shop, share, mute) = pdp_labels(true);
        assert_eq!(bundle, "Included in bundle");
        assert_eq!(nitro, "Get Nitro");
        assert_eq!(gift, "Gift Item");
        assert_eq!(shop, "Go to Shop");
        assert_eq!(share, "Share Link");
        assert_eq!(mute, "Unmute");
    }

    #[test]
    fn shop_promo_offer_badge_325802_intl() {
        for key in ["nb5PC/", "cNtuKF"] {
            assert!(dc_intl::has_key(key), "missing 325802 key {key}");
        }
        assert_eq!(dc_intl::t("nb5PC/"), "Promo");
        let tip = promo_offer_tooltip("Nitro 20% Off");
        assert!(tip.contains("Nitro 20% Off"), "got {tip}");
    }

    #[test]
    fn header_time_formats_current_time_without_placeholder() {
        let now = chrono::Local::now();
        let formatted = crate::ui::timestamps::header_time(now, now);
        assert!(!formatted.is_empty());
        assert!(
            formatted.contains(':') || formatted.contains('.'),
            "unexpected formatted time: {formatted}"
        );
    }
}
