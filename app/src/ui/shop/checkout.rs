//! Collectibles Shop Buy & Send a Gift Checkout flow (modules `44120`, `141393`, `773882`,
//! `998035`): Gift customization (recipient search + validation, custom message, soundboard
//! effect, emoji confetti), Review (live `GET /store/skus/{sku}/purchase` invoice preview,
//! currency picker, saved payment sources, legal fine print), Add Payment Method browser
//! handoff, `100027` email verification, `100029`/3DS authentication, and confirmation modals.

use super::data::{self, OtpInvoicePreview, Product, PurchaseError, SkuGiftInfoOptions, SkuPurchaseParams};
use crate::editor::{Editor, EditorEvent};
use crate::net::Request;
use crate::parity::Parity;
use crate::ui::nitro_purchase::{
    GIFT_MESSAGE_LIMIT, GiftConfetti, GiftSound, characters_left,
};
use crate::ui::settings::billing::purchase_token;
use crate::ui::settings::payment_sources::{PaymentSource, kind as ps_kind, sources_of};
use crate::ui::shop::checkout_review::{
    CheckoutMethod, LegalFinePrintVariant, format_currency_option, payment_modal_lock_badge,
    render_awaiting_authentication_body, render_purchase_legal_fine_print, review_cta_label,
    should_show_currency_select,
};
use super::text;
use crate::ui::{Root, cdn, color, editor_style, icon};
use dc_state::User;
use gpui::{
    AnyElement, Context, Entity, IntoElement, ScrollHandle, SharedString, Subscription, Window,
    div, img, prelude::*, px,
};
use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FiatStep {
    GiftCustomization,
    Review,
    AddPaymentHandoff,
    AwaitingEmailAuth,
    AwaitingAuthentication,
    ConfirmSelf,
    ConfirmGift,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RecipientValidity {
    Idle,
    Checking,
    Valid,
    Invalid,
}

#[derive(Clone, Debug)]
pub(crate) struct PendingShopPurchase {
    pub route: String,
    pub body: Value,
    pub rest_context: Value,
}

pub(crate) struct FiatCheckout {
    pub sku: String,
    pub gift: bool,
    pub step: FiatStep,
    pub load_id: String,
    pub purchase_token: String,
    pub recipient_id: Option<dc_state::Id>,
    pub recipient_validity: RecipientValidity,
    pub recipient_dropdown_open: bool,
    pub locked_recipient: bool,
    pub from_wishlist: bool,
    pub recipient_list_scroll: ScrollHandle,
    pub recipient_filter: Option<Entity<Editor>>,
    pub recipient_filter_sub: Option<Subscription>,
    pub gift_message: Option<Entity<Editor>>,
    pub gift_message_sub: Option<Subscription>,
    pub gift_style: u32,
    pub sound: Option<GiftSound>,
    pub confetti: Option<GiftConfetti>,
    pub payment_source_id: Option<String>,
    pub payment_dropdown_open: bool,
    pub currency: Option<String>,
    pub currency_dropdown_open: bool,
    pub invoice: Option<OtpInvoicePreview>,
    pub invoice_loading: bool,
    pub submitting: bool,
    pub error: Option<String>,
    pub auth_redirect_url: Option<String>,
    pub resent_notice: bool,
    pub gift_code: Option<String>,
    pub copied_gift_link: bool,
    pub last_purchase_request: Option<PendingShopPurchase>,
    pub scroll: ScrollHandle,
}

impl FiatCheckout {
    pub(crate) fn new(sku: String, gift: bool, payment_source_id: Option<String>) -> Self {
        Self {
            sku,
            gift,
            step: if gift {
                FiatStep::GiftCustomization
            } else {
                FiatStep::Review
            },
            load_id: uuid::Uuid::new_v4().to_string(),
            purchase_token: purchase_token(),
            recipient_id: None,
            recipient_validity: RecipientValidity::Idle,
            recipient_dropdown_open: false,
            locked_recipient: false,
            from_wishlist: false,
            recipient_list_scroll: ScrollHandle::new(),
            recipient_filter: None,
            recipient_filter_sub: None,
            gift_message: None,
            gift_message_sub: None,
            gift_style: 4,
            sound: None,
            confetti: None,
            payment_source_id,
            payment_dropdown_open: false,
            currency: None,
            currency_dropdown_open: false,
            invoice: None,
            invoice_loading: false,
            submitting: false,
            error: None,
            auth_redirect_url: None,
            resent_notice: false,
            gift_code: None,
            copied_gift_link: false,
            last_purchase_request: None,
            scroll: ScrollHandle::new(),
        }
    }
}

pub(crate) fn checkout_method_for_kind(kind: u64) -> Option<CheckoutMethod> {
    match kind {
        ps_kind::CARD => Some(CheckoutMethod::Card),
        ps_kind::PAYPAL => Some(CheckoutMethod::PayPal),
        ps_kind::SOFORT | ps_kind::SEPA_DEBIT => Some(CheckoutMethod::Sofort),
        ps_kind::GIROPAY => Some(CheckoutMethod::Giropay),
        ps_kind::PRZELEWY24 => Some(CheckoutMethod::Przelewy24),
        ps_kind::PAYSAFE_CARD => Some(CheckoutMethod::Paysafecard),
        ps_kind::GCASH => Some(CheckoutMethod::GCash),
        ps_kind::GRABPAY_MY => Some(CheckoutMethod::GrabPay),
        ps_kind::MOMO_WALLET => Some(CheckoutMethod::MoMoWallet),
        ps_kind::VENMO => Some(CheckoutMethod::Venmo),
        ps_kind::GOPAY_WALLET => Some(CheckoutMethod::GoPay),
        ps_kind::KAKAOPAY => Some(CheckoutMethod::KaKaoPay),
        ps_kind::BANCONTACT => Some(CheckoutMethod::Bancontact),
        ps_kind::EPS => Some(CheckoutMethod::Eps),
        ps_kind::IDEAL => Some(CheckoutMethod::Ideal),
        ps_kind::CASH_APP => Some(CheckoutMethod::CashAppPay),
        ps_kind::APPLE => Some(CheckoutMethod::Apple),
        ps_kind::PIX => Some(CheckoutMethod::Pix),
        ps_kind::PIX_AUTOMATICO => Some(CheckoutMethod::PixAutomatico),
        _ => None,
    }
}

fn default_payment_source_id(sources: &[PaymentSource]) -> Option<String> {
    sources
        .iter()
        .find(|s| s.is_default && !s.invalid)
        .or_else(|| sources.iter().find(|s| !s.invalid))
        .map(|s| s.id.clone())
}

fn user_display(user: &User) -> String {
    user.global_name
        .as_deref()
        .filter(|name| !name.is_empty())
        .unwrap_or(&user.username)
        .to_owned()
}

fn small_button(
    id: &'static str,
    label: String,
    primary: bool,
    disabled: bool,
    cx: &mut Context<Root>,
    on_click: impl Fn(&mut Root, &mut Window, &mut Context<Root>) + 'static,
) -> AnyElement {
    let (bg, hover_bg, fg) = if primary {
        ("--background-brand", "--brand-560", "--white")
    } else {
        (
            "--control-secondary-background-default",
            "--control-secondary-background-hover",
            "--text-strong",
        )
    };
    let mut btn = div()
        .id(id)
        .h(px(38.))
        .px(px(16.))
        .rounded(px(8.))
        .bg(color(bg))
        .flex()
        .items_center()
        .justify_center()
        .gap(px(6.));
    if disabled {
        btn = btn.opacity(0.5);
    } else {
        btn = btn
            .cursor_pointer()
            .hover(move |style| style.bg(color(hover_bg)))
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                on_click(this, window, cx);
            }));
    }
    btn.child(text(14., 18., 600., fg).child(label))
        .into_any_element()
}

impl Root {
    /// Opens the fiat Buy or Send a Gift checkout modal, optionally pre-selecting `recipient_id`.
    pub(super) fn shop_open_fiat_checkout_for(
        &mut self,
        sku: &str,
        gift: bool,
        recipient_id: Option<dc_state::Id>,
        from_wishlist: bool,
        cx: &mut Context<Self>,
    ) {
        self.request_billing();
        if self.nitro.sources.is_none() {
            self.refresh_payment_sources();
        }
        let sources = sources_of(self.nitro.sources.as_ref());
        let selected_source = default_payment_source_id(&sources);
        let mut checkout = FiatCheckout::new(sku.to_owned(), gift, selected_source);
        checkout.locked_recipient = recipient_id.is_some();
        checkout.from_wishlist = from_wishlist;

        if gift {
            let filter_editor = cx.new(|cx| {
                let mut editor = Editor::new(editor_style(), cx);
                editor.set_single_line(true);
                editor.set_placeholder(dc_intl::t("R0vK0N").to_owned());
                editor.set_reports_all_edits(true);
                editor
            });
            let filter_sub = cx.subscribe(&filter_editor, |this, _, event: &EditorEvent, cx| {
                match event {
                    EditorEvent::Edited => cx.notify(),
                    EditorEvent::Cancel => {
                        this.shop_escape_checkout(cx);
                    }
                    EditorEvent::Submit(_) => {}
                }
            });
            let msg_editor = cx.new(|cx| {
                let mut style = editor_style();
                style.text = "--text-strong".into();
                let mut editor = Editor::new(style, cx);
                editor.set_max_utf16(GIFT_MESSAGE_LIMIT);
                editor.set_reports_all_edits(true);
                editor.set_text(dc_intl::t("ZkOo1U"));
                editor
            });
            let msg_sub = cx.subscribe(&msg_editor, |this, _, event: &EditorEvent, cx| {
                match event {
                    EditorEvent::Edited => cx.notify(),
                    EditorEvent::Cancel => {
                        this.shop_escape_checkout(cx);
                    }
                    EditorEvent::Submit(_) => {}
                }
            });
            checkout.recipient_filter = Some(filter_editor);
            checkout.recipient_filter_sub = Some(filter_sub);
            checkout.gift_message = Some(msg_editor);
            checkout.gift_message_sub = Some(msg_sub);
        }

        self.shop.fiat_checkout = Some(checkout);
        if gift {
            if let Some(me) = self.stores.current_user.as_ref().map(|u| u.id) {
                self.request_badge_catalog(me);
            }
            self.request_gifting_art();
            self.gift_box_begin_open(cx);
            if let Some(uid) = recipient_id {
                self.shop_checkout_select_recipient(uid, cx);
            }
        } else {
            self.shop_checkout_fetch_preview(cx);
        }
        cx.notify();
    }

    /// Refreshes payment source selection after `nitro:sources` resolves.
    pub(in crate::ui) fn shop_checkout_sources_updated(&mut self, cx: &mut Context<Self>) {
        let sources = sources_of(self.nitro.sources.as_ref());
        let Some(checkout) = self.shop.fiat_checkout.as_mut() else {
            return;
        };
        let prev_source = checkout.payment_source_id.clone();
        let current_valid = checkout
            .payment_source_id
            .as_ref()
            .is_some_and(|id| sources.iter().any(|s| &s.id == id && !s.invalid));
        if !current_valid {
            checkout.payment_source_id = default_payment_source_id(&sources);
        }
        let should_fetch_preview = (checkout.step == FiatStep::AddPaymentHandoff
            && checkout.payment_source_id.is_some())
            || (checkout.step == FiatStep::Review && checkout.payment_source_id != prev_source);
        if checkout.step == FiatStep::AddPaymentHandoff && checkout.payment_source_id.is_some() {
            checkout.step = FiatStep::Review;
            checkout.error = None;
        }
        if should_fetch_preview {
            self.shop_checkout_fetch_preview(cx);
        }
        cx.notify();
    }

    fn shop_checkout_select_recipient(&mut self, user_id: dc_state::Id, cx: &mut Context<Self>) {
        let Some(checkout) = self.shop.fiat_checkout.as_mut() else {
            return;
        };
        checkout.recipient_id = Some(user_id);
        checkout.recipient_dropdown_open = false;
        checkout.recipient_validity = RecipientValidity::Checking;
        checkout.error = None;
        let sku = checkout.sku.clone();
        let _ = self.requests.send(Request::Rest {
            key: Some(format!("shop:checkout:recipient:{sku}:{user_id}")),
            method: reqwest::Method::GET,
            route: data::validate_gift_recipient_route(&sku, user_id),
            body: None,
        });
        cx.notify();
    }

    fn shop_checkout_fetch_preview(&mut self, cx: &mut Context<Self>) {
        let Some(checkout) = self.shop.fiat_checkout.as_mut() else {
            return;
        };
        checkout.invoice_loading = true;
        checkout.error = None;
        let sku = checkout.sku.clone();
        let route = data::sku_purchase_preview_route(
            &sku,
            checkout.gift,
            checkout.payment_source_id.as_deref(),
            checkout.currency.as_deref(),
        );
        let _ = self.requests.send(Request::Rest {
            key: Some(format!("shop:checkout:preview:{sku}")),
            method: reqwest::Method::GET,
            route,
            body: None,
        });
        cx.notify();
    }

    fn shop_checkout_submit(&mut self, cx: &mut Context<Self>) {
        let sources = sources_of(self.nitro.sources.as_ref());
        let nitro = self.shop_has_nitro();
        let Some(checkout) = self.shop.fiat_checkout.as_ref() else {
            return;
        };
        let sku = checkout.sku.clone();
        let selected_source = checkout
            .payment_source_id
            .as_ref()
            .and_then(|id| sources.iter().find(|s| &s.id == id))
            .cloned();

        let Some(source) = selected_source else {
            if let Some(checkout) = self.shop.fiat_checkout.as_mut() {
                checkout.step = FiatStep::AddPaymentHandoff;
                checkout.error = None;
            }
            self.open_billing_browser_handoff("/billing/payment-sources/create");
            cx.notify();
            return;
        };
        if source.invalid {
            if let Some(checkout) = self.shop.fiat_checkout.as_mut() {
                checkout.error = Some(
                    "Selected payment method is invalid. Please select or add another payment method."
                        .to_owned(),
                );
            }
            cx.notify();
            return;
        }
        if !data::supports_direct_purchase(source.kind) {
            if let Some(checkout) = self.shop.fiat_checkout.as_mut() {
                checkout.step = FiatStep::AwaitingAuthentication;
                checkout.auth_redirect_url = None;
                checkout.error = None;
            }
            self.open_billing_browser_handoff(&format!("/shop#itemSkuId={sku}"));
            cx.notify();
            return;
        }

        let product_price = self
            .shop_product(&sku)
            .and_then(|p| p.fiat_price(nitro).cloned());
        let (expected_amount, expected_currency) = if let Some(inv) = checkout.invoice.as_ref() {
            (inv.total, inv.currency.clone())
        } else if let Some(price) = product_price.as_ref() {
            (
                price.sale_amount.unwrap_or(price.amount),
                price.currency.clone(),
            )
        } else {
            (0, checkout.currency.clone().unwrap_or_else(|| "usd".to_owned()))
        };

        let gift_info = if checkout.gift {
            let Some(recipient_id) = checkout.recipient_id else {
                if let Some(checkout) = self.shop.fiat_checkout.as_mut() {
                    checkout.step = FiatStep::GiftCustomization;
                }
                cx.notify();
                return;
            };
            let custom_message = checkout
                .gift_message
                .as_ref()
                .map(|ed| ed.read(cx).text().to_owned())
                .unwrap_or_default();
            Some(SkuGiftInfoOptions {
                recipient_id,
                custom_message,
                gift_style: Some(checkout.gift_style),
                sound_id: checkout.sound.as_ref().map(|s| s.id.clone()),
                emoji_id: checkout.confetti.as_ref().and_then(|c| c.id),
                emoji_name: checkout
                    .confetti
                    .as_ref()
                    .map(|c| c.glyph.clone().unwrap_or_else(|| c.name.clone())),
            })
        } else {
            None
        };

        let load_id = checkout.load_id.clone();
        let route = format!("/store/skus/{sku}/purchase");
        let context = serde_json::json!({ "load_id": load_id });
        let body = data::sku_purchase_body(&SkuPurchaseParams {
            gift: checkout.gift,
            payment_source_id: &source.id,
            expected_amount,
            expected_currency: &expected_currency,
            purchase_token: &checkout.purchase_token,
            load_id: &checkout.load_id,
            country_code: None,
            gift_info: gift_info.as_ref(),
        });
        if let Some(checkout) = self.shop.fiat_checkout.as_mut() {
            checkout.submitting = true;
            checkout.error = None;
            checkout.last_purchase_request = Some(PendingShopPurchase {
                route: route.clone(),
                body: body.clone(),
                rest_context: context.clone(),
            });
        }
        let _ = self.requests.send(Request::RestWithContext {
            key: Some("shop:checkout:purchase".to_owned()),
            method: reqwest::Method::POST,
            route,
            body: Some(body),
            context,
        });
        cx.notify();
    }

    fn shop_checkout_resend_email(&mut self, cx: &mut Context<Self>) {
        let Some(token) = self
            .shop
            .fiat_checkout
            .as_ref()
            .map(|c| c.purchase_token.clone())
        else {
            return;
        };
        if let Some(checkout) = self.shop.fiat_checkout.as_mut() {
            checkout.resent_notice = false;
            checkout.error = None;
        }
        let _ = self.requests.send(Request::Rest {
            key: Some("shop:checkout:resend".to_owned()),
            method: reqwest::Method::POST,
            route: "/store/email/resend-payment-verification".to_owned(),
            body: Some(data::resend_payment_verification_body(&token)),
        });
        cx.notify();
    }

    /// Handles `shop:checkout:*` REST answers (`recipient`, `preview`, `purchase`, `resend`).
    pub(super) fn shop_checkout_fetched(
        &mut self,
        key: &str,
        report: &Value,
        cx: &mut Context<Self>,
    ) {
        let ok = report["ok"] == true;
        let status = report["status"].as_u64().unwrap_or(0) as u16;
        let body = &report["body"];

        if let Some(rest) = key.strip_prefix("shop:checkout:recipient:") {
            if let Some((sku, uid_str)) = rest.split_once(':')
                && let Ok(uid) = uid_str.parse::<dc_state::Id>()
                && let Some(checkout) = self.shop.fiat_checkout.as_mut()
                && checkout.sku == sku
                && checkout.recipient_id == Some(uid)
            {
                checkout.recipient_validity = if ok && body["valid"] == true {
                    RecipientValidity::Valid
                } else {
                    RecipientValidity::Invalid
                };
            }
            cx.notify();
            return;
        }

        if let Some(sku) = key.strip_prefix("shop:checkout:preview:") {
            if let Some(checkout) = self.shop.fiat_checkout.as_mut()
                && checkout.sku == sku
            {
                checkout.invoice_loading = false;
                if ok {
                    if let Some(inv) = data::parse_otp_invoice_preview(body) {
                        if checkout.currency.is_none() {
                            checkout.currency = Some(inv.currency.clone());
                        }
                        checkout.invoice = Some(inv);
                    }
                } else {
                    let PurchaseError::Message(msg) = data::parse_purchase_error(status, body)
                    else {
                        cx.notify();
                        return;
                    };
                    if checkout.step == FiatStep::Review {
                        checkout.error = Some(msg);
                    }
                }
            }
            cx.notify();
            return;
        }

        if key == "shop:checkout:resend" {
            if let Some(checkout) = self.shop.fiat_checkout.as_mut() {
                if ok {
                    checkout.resent_notice = true;
                } else if let PurchaseError::Message(msg) = data::parse_purchase_error(status, body)
                {
                    checkout.error = Some(msg);
                }
            }
            cx.notify();
            return;
        }

        if key == "shop:checkout:purchase" {
            if !ok
                && let Some((challenge, invalid_retry)) =
                    super::super::rest_captcha::parse_captcha_response(report)
                && let Some(pending) = self
                    .shop
                    .fiat_checkout
                    .as_ref()
                    .and_then(|c| c.last_purchase_request.clone())
            {
                if let Some(checkout) = self.shop.fiat_checkout.as_mut() {
                    checkout.submitting = true;
                    checkout.error = None;
                }
                self.open_rest_captcha(
                    challenge,
                    super::super::rest_captcha::PendingRestRequest {
                        key: "shop:checkout:purchase".to_owned(),
                        method: reqwest::Method::POST,
                        route: pending.route,
                        body: Some(pending.body),
                        rest_context: Some(pending.rest_context),
                        context: super::super::rest_captcha::CaptchaContext::ShopPurchase,
                    },
                    super::super::rest_captcha::invalid_retry_note(invalid_retry),
                    cx,
                );
                return;
            }
            let mut open_url: Option<String> = None;
            let mut browser_handoff_sku: Option<String> = None;
            let mut refresh_after_success = false;
            let mut bought_for_self = false;
            if let Some(checkout) = self.shop.fiat_checkout.as_mut() {
                checkout.submitting = false;
                checkout.last_purchase_request = None;
                if ok {
                    checkout.error = None;
                    checkout.gift_code = body["gift_code"]
                        .as_str()
                        .or_else(|| body["code"].as_str())
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned);
                    checkout.step = if checkout.gift {
                        FiatStep::ConfirmGift
                    } else {
                        bought_for_self = true;
                        FiatStep::ConfirmSelf
                    };
                    refresh_after_success = true;
                } else {
                    match data::parse_purchase_error(status, body) {
                        PurchaseError::EmailVerificationRequired => {
                            checkout.step = FiatStep::AwaitingEmailAuth;
                            checkout.resent_notice = false;
                        }
                        PurchaseError::RequiresAuthentication { redirect_url } => {
                            if redirect_url.is_none() {
                                browser_handoff_sku = Some(checkout.sku.clone());
                            }
                            open_url = redirect_url.clone();
                            checkout.auth_redirect_url = redirect_url;
                            checkout.step = FiatStep::AwaitingAuthentication;
                        }
                        PurchaseError::Message(msg) => {
                            checkout.error = Some(msg);
                        }
                    }
                }
            }
            if let Some(sku) = browser_handoff_sku {
                self.open_billing_browser_handoff(&format!("/shop#itemSkuId={sku}"));
            }
            #[cfg(not(feature = "capture"))]
            if let Some(url) = open_url {
                cx.open_url(&url);
            }
            #[cfg(feature = "capture")]
            let _ = open_url;
            if refresh_after_success {
                if bought_for_self {
                    self.shop_refresh_purchases();
                }
                let _ = self.requests.send(Request::Fetch {
                    key: "shop:balance".to_owned(),
                    route: data::BALANCE_ROUTE.to_owned(),
                });
                if let Some(user) = self.stores.current_user.as_ref().map(|u| u.id) {
                    let _ = self.requests.send(Request::Fetch {
                        key: "shop:profile".to_owned(),
                        route: data::own_profile_route(user),
                    });
                }
            }
            cx.notify();
        }
    }

    fn shop_checkout_close_pickers(&mut self) {
        self.soundboard.gift_picker = None;
        if self
            .picker
            .as_ref()
            .is_some_and(|p| p.target == super::super::picker::Target::GiftConfetti)
        {
            self.picker = None;
        }
    }

    /// Closes open pickers/dropdowns inside Shop fiat checkout, or the checkout modal itself.
    pub(in crate::ui) fn shop_escape_checkout(&mut self, cx: &mut Context<Self>) -> bool {
        if self.shop.fiat_checkout.is_none() {
            return false;
        }
        if self.soundboard.gift_picker.is_some()
            || self
                .picker
                .as_ref()
                .is_some_and(|p| p.target == super::super::picker::Target::GiftConfetti)
        {
            self.shop_checkout_close_pickers();
            cx.notify();
            return true;
        }
        if let Some(checkout) = self.shop.fiat_checkout.as_mut() {
            if checkout.recipient_dropdown_open {
                checkout.recipient_dropdown_open = false;
                cx.notify();
                return true;
            }
            if checkout.payment_dropdown_open {
                checkout.payment_dropdown_open = false;
                cx.notify();
                return true;
            }
            if checkout.currency_dropdown_open {
                checkout.currency_dropdown_open = false;
                cx.notify();
                return true;
            }
        }
        self.cancel_rest_captcha_if(&super::super::rest_captcha::CaptchaContext::ShopPurchase);
        self.shop.fiat_checkout = None;
        self.release_gift_box_if_unused(cx);
        cx.notify();
        true
    }

    /// Renders the active Shop fiat Buy / Send a Gift modal (over the product detail view or standalone).
    pub(super) fn shop_fiat_checkout_modal(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (step, sku, gift) = {
            let c = self.shop.fiat_checkout.as_ref()?;
            (c.step, c.sku.clone(), c.gift)
        };
        let Some(product) = self.shop_product(&sku) else {
            let title = if gift {
                dc_intl::t("JCFN/y").to_owned()
            } else {
                dc_intl::tr("Loading...").to_owned()
            };
            let body = div()
                .px(px(24.))
                .py(px(48.))
                .flex()
                .items_center()
                .justify_center()
                .child(text(14., 18., 500., "--text-muted").child(dc_intl::tr("Loading...")))
                .into_any_element();
            return Some(self.checkout_shell(480., title, body, div().into_any_element(), cx));
        };

        match step {
            FiatStep::GiftCustomization => {
                Some(self.shop_checkout_gift_step(&product, window, cx))
            }
            FiatStep::Review => Some(self.shop_checkout_review_step(&product, window, cx)),
            FiatStep::AddPaymentHandoff => Some(self.shop_checkout_add_payment_step(cx)),
            FiatStep::AwaitingEmailAuth => Some(self.shop_checkout_email_auth_step(cx)),
            FiatStep::AwaitingAuthentication => {
                Some(self.shop_checkout_auth_step(cx))
            }
            FiatStep::ConfirmSelf => Some(self.shop_collected(&product, false, window, cx)),
            FiatStep::ConfirmGift => Some(self.shop_checkout_confirm_gift_step(&product, window, cx)),
        }
    }

    fn checkout_shell(
        &self,
        width: f32,
        title: String,
        body: AnyElement,
        footer: AnyElement,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        use crate::ui::motion::Posed as _;
        let pose = crate::ui::motion::modal_pose("shop-checkout");
        let panel = div()
            .id("shop-checkout")
            .parity("shop-checkout")
            .occlude()
            .w(px(width))
            .max_h(px(620.))
            .rounded(px(12.))
            .border_1()
            .border_color(color("--border-subtle"))
            .bg(color("--modal-background"))
            .shadow(vec![super::super::shadow_high()])
            .flex()
            .flex_col()
            .overflow_hidden()
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .px(px(24.))
                    .pt(px(20.))
                    .pb(px(14.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.))
                    .child(text(20., 24., 700., "--text-strong").child(title))
                    .child(
                        div()
                            .id("shop-checkout-close")
                            .size(px(28.))
                            .rounded(px(6.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(|style| style.bg(color("--background-mod-subtle")))
                            .on_click(cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                this.shop_checkout_close_pickers();
                                this.shop.fiat_checkout = None;
                                this.release_gift_box_if_unused(cx);
                                cx.notify();
                            }))
                            .child(icon("close", 18., "--interactive-icon-default")),
                    ),
            )
            .child(body)
            .child(
                div()
                    .px(px(24.))
                    .py(px(16.))
                    .border_t_1()
                    .border_color(color("--border-subtle"))
                    .bg(color("--background-base-low"))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.))
                    .child(footer),
            );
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
                this.shop_escape_checkout(cx);
            }))
            .child(panel.posed(pose))
            .into_any_element()
    }

    fn shop_checkout_gift_preview(
        &mut self,
        product: &Product,
        target_user: Option<&User>,
        size: f32,
        surface: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let resolved = product.resolved_variant(self.shop_active_variant_index(product));
        let item = resolved.items.first();
        let holder = target_user
            .cloned()
            .or_else(|| self.stores.current_user.clone());
        let user_avatar = holder
            .as_ref()
            .and_then(|u| self.shop_user_avatar_image(u, 160));
        let display_name = holder.as_ref().map(user_display).unwrap_or_default();
        let avatar_circle = |avatar_px: f32, fallback_name: &str| -> AnyElement {
            let inner: AnyElement = match user_avatar.clone() {
                Some(image) => img(image)
                    .size_full()
                    .rounded_full()
                    .object_fit(gpui::ObjectFit::Cover)
                    .into_any_element(),
                None => text(avatar_px * 0.44, avatar_px * 0.55, 700., "--white")
                    .child(
                        fallback_name
                            .chars()
                            .next()
                            .unwrap_or('?')
                            .to_uppercase()
                            .to_string(),
                    )
                    .into_any_element(),
            };
            div()
                .size(px(avatar_px))
                .rounded_full()
                .overflow_hidden()
                .bg(color("--background-brand"))
                .flex()
                .items_center()
                .justify_center()
                .child(inner)
                .into_any_element()
        };
        match resolved.kind {
            data::KIND_AVATAR_DECORATION => {
                let id = item.map_or(resolved.sku_id.clone(), |i| i.sku_id.clone());
                let avatar_px = size * 0.48;
                let ring_px = size * 0.58;
                let deco_art = self.shop_animated_media(
                    &format!("shop-gift-deco-{surface}-{id}"),
                    &data::item_animated(&id),
                    &super::cards::item_static(&id),
                    true,
                    (ring_px, ring_px),
                    0.,
                    false,
                    window,
                    cx,
                );
                div()
                    .size(px(size))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        div()
                            .relative()
                            .size(px(ring_px))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(avatar_circle(avatar_px, &display_name))
                            .children(deco_art),
                    )
                    .into_any_element()
            }
            data::KIND_PROFILE_FRAME | data::KIND_PROFILE_EFFECT => {
                let card_w = size * 0.88;
                let card_h = size * 0.66;
                let frame_art: Vec<_> = if resolved.kind == data::KIND_PROFILE_FRAME {
                    item.map(|it| {
                        it.layers
                            .iter()
                            .map(|layer| {
                                format!(
                                    "https://cdn.discordapp.com/media/v1/collectibles-shop/{}/{layer}/static",
                                    it.sku_id
                                )
                            })
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default()
                    .iter()
                    .filter_map(|url| self.shop_img(url))
                    .collect()
                } else {
                    Vec::new()
                };
                let effect_sku = item
                    .and_then(|it| it.sku_id.parse::<u64>().ok())
                    .or_else(|| resolved.sku_id.parse::<u64>().ok());
                let effect = (resolved.kind == data::KIND_PROFILE_EFFECT)
                    .then_some(effect_sku)
                    .flatten()
                    .and_then(|sku| {
                        let cfg =
                            crate::ui::profile_effects::Surface::shop_preview(card_w, true, true);
                        self.profile_effect_layer(
                            &format!("shop-gift-fx-{surface}-{sku}"),
                            sku,
                            cfg,
                            window,
                            cx,
                        )
                    });
                let holder_banner_img = holder
                    .as_ref()
                    .and_then(|u| self.profile_banner_image_in(u.id, None));
                let holder_banner_fill = holder
                    .as_ref()
                    .map(|u| self.profile_banner_fill(u, None))
                    .unwrap_or_else(|| color("--background-brand"));
                div()
                    .size(px(size))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        div()
                            .relative()
                            .w(px(card_w))
                            .h(px(card_h))
                            .rounded(px(8.))
                            .overflow_hidden()
                            .border_1()
                            .border_color(color("--border-subtle"))
                            .bg(color("--background-surface-high"))
                            .child(
                                div()
                                    .h(px(card_h * 0.44))
                                    .w_full()
                                    .relative()
                                    .overflow_hidden()
                                    .bg(holder_banner_fill)
                                    .children(holder_banner_img.map(|image| {
                                        img(image)
                                            .size_full()
                                            .object_fit(gpui::ObjectFit::Cover)
                                    })),
                            )
                            .child(
                                div()
                                    .absolute()
                                    .left(px(10.))
                                    .top(px(card_h * 0.24))
                                    .p(px(3.))
                                    .rounded_full()
                                    .bg(color("--background-surface-high"))
                                    .child(avatar_circle(size * 0.22, &display_name)),
                            )
                            .when(!display_name.is_empty(), |card| {
                                card.child(
                                    div()
                                        .absolute()
                                        .left(px(12.))
                                        .bottom(px(10.))
                                        .right(px(12.))
                                        .child(
                                            text(13., 16., 700., "--text-strong")
                                                .truncate()
                                                .child(display_name),
                                        ),
                                )
                            })
                            .children(effect)
                            .children(frame_art.into_iter().map(|art| {
                                img(art)
                                    .absolute()
                                    .top_0()
                                    .left_0()
                                    .size_full()
                                    .object_fit(gpui::ObjectFit::Cover)
                            })),
                    )
                    .into_any_element()
            }
            _ => self.shop_preview(product, surface, size, false, true, window, cx),
        }
    }

    fn recipient_avatar_badge(&mut self, user: &User, size: f32) -> AnyElement {
        let cdn_side = if size > 32. { 128 } else { 64 };
        let art = user
            .avatar
            .as_deref()
            .map(|hash| cdn::user_avatar(user.id, hash, cdn_side, false))
            .and_then(|url| self.shop_img(&url));
        let initial = user_display(user)
            .chars()
            .next()
            .unwrap_or('?')
            .to_uppercase()
            .to_string();
        div()
            .flex_none()
            .size(px(size))
            .rounded_full()
            .overflow_hidden()
            .bg(color("--background-brand"))
            .flex()
            .items_center()
            .justify_center()
            .child(match art {
                Some(image) => img(image)
                    .size_full()
                    .rounded_full()
                    .object_fit(gpui::ObjectFit::Cover)
                    .into_any_element(),
                None => text(size * 0.48, size * 0.6, 700., "--white")
                    .child(initial)
                    .into_any_element(),
            })
            .into_any_element()
    }

    fn gift_summary_thumbnail(
        &mut self,
        product: &Product,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let resolved = product.resolved_variant(self.shop_active_variant_index(product));
        let item = resolved.items.first();
        match resolved.kind {
            data::KIND_NAMEPLATE => self.shop_nameplate_mini_preview(&resolved, 42.),
            data::KIND_AVATAR_DECORATION => {
                let id = item.map_or(resolved.sku_id.as_str(), |it| it.sku_id.as_str());
                let art = self.shop_img_box(&super::cards::item_static(id), 42., 42.);
                div()
                    .flex_none()
                    .size(px(42.))
                    .rounded(px(4.))
                    .overflow_hidden()
                    .bg(color("--background-mod-subtle"))
                    .flex()
                    .items_center()
                    .justify_center()
                    .children(art.map(|pic| {
                        img(pic)
                            .size_full()
                            .rounded(px(4.))
                            .object_fit(gpui::ObjectFit::Contain)
                    }))
                    .into_any_element()
            }
            data::KIND_PROFILE_EFFECT | data::KIND_PROFILE_FRAME => {
                let thumb_url = item
                    .and_then(|it| it.thumbnail.clone())
                    .or_else(|| {
                        item.and_then(|it| {
                            it.layers.first().map(|layer| {
                                format!(
                                    "https://cdn.discordapp.com/media/v1/collectibles-shop/{}/{layer}/static",
                                    it.sku_id
                                )
                            })
                        })
                    })
                    .unwrap_or_else(|| super::cards::item_static(&resolved.sku_id));
                let art = self.shop_img_box(&thumb_url, 42., 52.);
                div()
                    .flex_none()
                    .w(px(42.))
                    .h(px(52.))
                    .rounded(px(4.))
                    .overflow_hidden()
                    .bg(color("--background-mod-subtle"))
                    .children(art.map(|pic| {
                        img(pic)
                            .size_full()
                            .rounded(px(4.))
                            .object_fit(gpui::ObjectFit::Cover)
                    }))
                    .into_any_element()
            }
            data::KIND_BUNDLE => {
                let art = resolved
                    .fg_static
                    .as_deref()
                    .and_then(|url| self.shop_img_box(url, 52., 52.));
                let fallback = if art.is_none() {
                    Some(self.shop_preview(&resolved, "checkout-gift-thumb", 52., false, false, window, cx))
                } else {
                    None
                };
                div()
                    .flex_none()
                    .size(px(52.))
                    .rounded(px(4.))
                    .overflow_hidden()
                    .bg(color("--background-mod-subtle"))
                    .children(art.map(|pic| {
                        img(pic)
                            .size_full()
                            .rounded(px(4.))
                            .object_fit(gpui::ObjectFit::Cover)
                    }))
                    .children(fallback)
                    .into_any_element()
            }
            _ => div()
                .flex_none()
                .size(px(42.))
                .rounded(px(4.))
                .overflow_hidden()
                .bg(color("--background-mod-subtle"))
                .child(self.shop_preview(
                    &resolved,
                    "checkout-gift-thumb",
                    42.,
                    false,
                    false,
                    window,
                    cx,
                ))
                .into_any_element(),
        }
    }

    fn shop_checkout_gift_step(
        &mut self,
        product: &Product,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        use crate::ui::motion::Posed as _;
        let (
            recipient_id,
            validity,
            dropdown_open,
            locked_recipient,
            from_wishlist,
            recipient_list_scroll,
            filter_editor,
            msg_editor,
            sound,
            confetti,
        ) = {
            let Some(c) = self.shop.fiat_checkout.as_ref() else {
                return div().into_any_element();
            };
            (
                c.recipient_id,
                c.recipient_validity,
                c.recipient_dropdown_open,
                c.locked_recipient,
                c.from_wishlist,
                c.recipient_list_scroll.clone(),
                c.recipient_filter.clone(),
                c.gift_message.clone(),
                c.sound.clone(),
                c.confetti.clone(),
            )
        };

        let me_id = self.stores.current_user.as_ref().map(|u| u.id);
        let mut seen_ids = std::collections::HashSet::new();
        let mut candidates: Vec<User> = Vec::new();
        for user in self.stores.friends() {
            if !user.bot && Some(user.id) != me_id && seen_ids.insert(user.id) {
                candidates.push(user.clone());
            }
        }
        for dm in self.stores.pickable_private_channels() {
            if dm.kind == 1 && dm.recipients.len() == 1 {
                let uid = dm.recipients[0];
                if Some(uid) != me_id
                    && let Some(user) = self.stores.users.get(&uid)
                    && !user.bot
                    && seen_ids.insert(user.id)
                {
                    candidates.push(user.clone());
                }
            }
        }
        let selected_friend = recipient_id
            .and_then(|uid| candidates.iter().find(|u| u.id == uid).cloned())
            .or_else(|| recipient_id.and_then(|uid| self.stores.users.get(&uid).cloned()));
        let filter_query = filter_editor
            .as_ref()
            .map(|ed| ed.read(cx).text().trim().to_ascii_lowercase())
            .unwrap_or_default();
        let filtered_friends: Vec<User> = candidates
            .into_iter()
            .filter(|user| {
                if filter_query.is_empty() {
                    return true;
                }
                user.username.to_ascii_lowercase().contains(&filter_query)
                    || user_display(user).to_ascii_lowercase().contains(&filter_query)
            })
            .collect();

        let static_recipient = (from_wishlist)
            .then(|| {
                selected_friend.as_ref().map(|user| {
                    let avatar = self.recipient_avatar_badge(user, 44.);
                    let display = user_display(user);
                    let handle = user.username.clone();
                    (avatar, display, handle)
                })
            })
            .flatten();
        let selected_badge = (!from_wishlist)
            .then(|| {
                selected_friend.as_ref().map(|user| {
                    let avatar = self.recipient_avatar_badge(user, 22.);
                    let name = user_display(user);
                    (avatar, name)
                })
            })
            .flatten();
        let friend_rows: Vec<(dc_state::Id, AnyElement, String, String)> =
            if !from_wishlist && dropdown_open && !locked_recipient {
                filtered_friends
                    .iter()
                    .map(|user| {
                        (
                            user.id,
                            self.recipient_avatar_badge(user, 28.),
                            user_display(user),
                            format!("@{}", user.username),
                        )
                    })
                    .collect()
            } else {
                Vec::new()
            };

        let msg_text = msg_editor
            .as_ref()
            .map(|ed| ed.read(cx).text().to_owned())
            .unwrap_or_default();
        let msg_focused = msg_editor
            .as_ref()
            .is_some_and(|ed| gpui::Focusable::focus_handle(ed.read(cx), cx).is_focused(window));
        let chars_left = characters_left(&msg_text);
        let nitro = self.shop_has_nitro();
        let resolved = product.resolved_variant(self.shop_active_variant_index(product));
        let price_text = resolved
            .fiat_price(nitro)
            .or_else(|| product.fiat_price(nitro))
            .map(|p| p.text())
            .unwrap_or_default();
        let subtitle = match resolved.kind {
            data::KIND_NAMEPLATE => Some(dc_intl::t("x5CoXR")),
            data::KIND_AVATAR_DECORATION => Some(dc_intl::t("7v0T9P")),
            data::KIND_PROFILE_EFFECT => Some(dc_intl::t("wR5wOo")),
            data::KIND_PROFILE_FRAME => Some(dc_intl::t("GWrZOd")),
            _ => None,
        };
        let gift_thumb = self.gift_summary_thumbnail(product, window, cx);
        let recipient_owns = validity == RecipientValidity::Invalid;

        let dropdown_overlay = (!from_wishlist && dropdown_open && !locked_recipient).then(|| {
            gpui::deferred(
                div()
                    .id("shop-gift-recipient-menu")
                    .occlude()
                    .absolute()
                    .left(px(-1.))
                    .right(px(-1.))
                    .top(gpui::relative(1.))
                    .mt(px(4.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(color("--border-subtle"))
                    .bg(color("--background-surface-highest"))
                    .shadow(vec![super::super::shadow_high()])
                    .p(px(6.))
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .on_mouse_down_out(cx.listener(|this, event: &gpui::MouseDownEvent, _, cx| {
                        let on_trigger = this
                            .tip_anchors
                            .borrow()
                            .get("shop-gift-recipient-select")
                            .is_some_and(|field| field.contains(&event.position));
                        if !on_trigger
                            && let Some(c) = this.shop.fiat_checkout.as_mut()
                            && c.recipient_dropdown_open
                        {
                            c.recipient_dropdown_open = false;
                            cx.notify();
                        }
                    }))
                    .children(filter_editor.map(|editor| {
                        div()
                            .px(px(8.))
                            .py(px(6.))
                            .rounded(px(6.))
                            .bg(color("--input-background-default"))
                            .child(editor)
                    }))
                    .child(
                        div()
                            .relative()
                            .max_h(px(180.))
                            .child(
                                div()
                                    .id("shop-gift-recipient-list")
                                    .max_h(px(180.))
                                    .overflow_y_scroll()
                                    .track_scroll(&recipient_list_scroll)
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.))
                                    .when(friend_rows.is_empty(), |list| {
                                        list.child(
                                            div()
                                                .px(px(8.))
                                                .py(px(10.))
                                                .child(
                                                    text(13., 18., 400., "--text-muted")
                                                        .child("No matching friends found."),
                                                ),
                                        )
                                    })
                                    .children(friend_rows.into_iter().map(
                                        |(uid, avatar, display, tag)| {
                                            div()
                                                .id(SharedString::from(format!(
                                                    "shop-gift-friend-{uid}"
                                                )))
                                                .px(px(8.))
                                                .py(px(6.))
                                                .rounded(px(6.))
                                                .flex()
                                                .items_center()
                                                .gap(px(8.))
                                                .cursor_pointer()
                                                .hover(|s| s.bg(color("--background-mod-subtle")))
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    cx.stop_propagation();
                                                    this.shop_checkout_select_recipient(uid, cx);
                                                }))
                                                .child(avatar)
                                                .child(
                                                    div()
                                                        .flex_1()
                                                        .min_w_0()
                                                        .flex()
                                                        .items_baseline()
                                                        .gap(px(6.))
                                                        .child(
                                                            text(14., 18., 500., "--text-strong")
                                                                .child(display),
                                                        )
                                                        .child(
                                                            text(12., 16., 400., "--text-muted")
                                                                .child(tag),
                                                        ),
                                                )
                                        },
                                    )),
                            )
                            .child(crate::ui::settings::auto_scrollbar(recipient_list_scroll)),
                    ),
            )
            .with_priority(99)
        });

        let recipient_section = div()
            .relative()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(text(16., 20., 500., "--text-strong").child(dc_intl::t("xFn72s")))
            .child(if from_wishlist {
                match static_recipient {
                    Some((avatar, display, handle)) => div()
                        .id("shop-gift-recipient-static")
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(avatar)
                        .child(
                            text(16., 20., 500., "--text-strong")
                                .max_w(px(200.))
                                .truncate()
                                .child(display),
                        )
                        .child(
                            text(16., 20., 400., "--text-muted")
                                .max_w(px(200.))
                                .truncate()
                                .child(handle),
                        )
                        .into_any_element(),
                    None => div()
                        .h(px(44.))
                        .flex()
                        .items_center()
                        .child(text(14., 18., 400., "--text-muted").child(dc_intl::t("R0vK0N")))
                        .into_any_element(),
                }
            } else {
                div()
                    .id("shop-gift-recipient-select")
                    .relative()
                    .h(px(40.))
                    .px(px(12.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(color(if dropdown_open && !locked_recipient {
                        "--text-link"
                    } else {
                        "--border-subtle"
                    }))
                    .bg(color("--background-base-lowest"))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .when(!locked_recipient, |trigger| {
                        trigger.cursor_pointer().on_click(cx.listener(|this, _, window, cx| {
                            cx.stop_propagation();
                            let mut focus_filter = None;
                            if let Some(checkout) = this.shop.fiat_checkout.as_mut() {
                                checkout.recipient_dropdown_open =
                                    !checkout.recipient_dropdown_open;
                                if checkout.recipient_dropdown_open {
                                    focus_filter = checkout.recipient_filter.clone();
                                }
                            }
                            if let Some(editor) = focus_filter {
                                window.focus(
                                    &gpui::Focusable::focus_handle(editor.read(cx), cx),
                                    cx,
                                );
                            }
                            cx.notify();
                        }))
                    })
                    .child(self.anchor_probe("shop-gift-recipient-select"))
                    .child(match selected_badge {
                        Some((avatar, name)) => div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(avatar)
                            .child(text(14., 18., 500., "--text-strong").truncate().child(name))
                            .into_any_element(),
                        None => text(14., 18., 400., "--text-muted")
                            .child(dc_intl::t("R0vK0N"))
                            .into_any_element(),
                    })
                    .when(!locked_recipient, |trigger| {
                        trigger.child(icon(
                            if dropdown_open {
                                "clips_chevron_up"
                            } else {
                                "clips_chevron_down"
                            },
                            16.,
                            "--interactive-icon-default",
                        ))
                    })
                    .children(dropdown_overlay)
                    .into_any_element()
            })
            .when(validity == RecipientValidity::Checking, |col| {
                col.child(
                    text(12., 16., 500., "--text-muted")
                        .child("Checking recipient eligibility..."),
                )
            });

        let effect_button = |id: &'static str,
                             glyph: &'static str,
                             label: String,
                             chosen: Option<String>,
                             cx: &mut Context<Self>| {
            div()
                .id(id)
                .relative()
                .flex_none()
                .w(px(172.))
                .h(px(32.))
                .px(px(10.))
                .rounded(px(8.))
                .border_1()
                .border_color(color("--border-muted"))
                .bg(color("--background-mod-subtle"))
                .hover(|s| s.bg(color("--control-secondary-background-hover")))
                .cursor_pointer()
                .flex()
                .items_center()
                .justify_center()
                .gap(px(6.))
                .child(icon(glyph, 14., "--icon-strong"))
                .child(
                    text(14., 18., 600., "--text-strong")
                        .min_w(px(0.))
                        .truncate()
                        .child(chosen.unwrap_or(label)),
                )
                .child(self.anchor_probe(id))
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    let Some(anchor) = this.tip_anchors.borrow().get(id).copied() else {
                        return;
                    };
                    let at = gpui::point(anchor.left(), anchor.top());
                    if id == "shop-gift-sound-btn" {
                        this.picker = None;
                        this.soundboard_gift_open(at, window, cx);
                    } else {
                        this.soundboard_gift_close(window, cx);
                        this.open_picker(
                            super::super::picker::Target::GiftConfetti,
                            at,
                            window,
                            cx,
                        );
                    }
                    cx.notify();
                }))
        };

        let sound_chip = sound
            .as_ref()
            .map(|s| format!("{} {}", s.emoji.as_deref().unwrap_or("🔊"), s.name));
        let confetti_chip = confetti.as_ref().map(|c| {
            format!(
                "{} {}",
                c.glyph.as_deref().unwrap_or("✨"),
                c.name
            )
        });
        let wumpus = self.gift_box_animation(435., 338.3, window, cx);
        let left_col = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .child(
                div()
                    .relative()
                    .flex_none()
                    .h(px(312.))
                    .child(
                        div()
                            .absolute()
                            .top(px(-29.3))
                            .left_0()
                            .right_0()
                            .flex()
                            .justify_center()
                            .child(wumpus),
                    ),
            )
            .child(
                div()
                    .mt(px(12.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(12.))
                    .child(effect_button(
                        "shop-gift-sound-btn",
                        "gift_sound_effect",
                        dc_intl::t("aThJz8").to_owned(),
                        sound_chip,
                        cx,
                    ))
                    .child(effect_button(
                        "shop-gift-confetti-btn",
                        "msg_react",
                        dc_intl::t("Hl2Ige").to_owned(),
                        confetti_chip,
                        cx,
                    )),
            )
            .when(sound.is_some() || confetti.is_some(), |col| {
                col.child(
                    div()
                        .mt(px(6.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .gap(px(12.))
                        .when(sound.is_some(), |row| {
                            row.child(
                                div()
                                    .id("shop-gift-clear-sound")
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if let Some(c) = this.shop.fiat_checkout.as_mut() {
                                            c.sound = None;
                                        }
                                        cx.notify();
                                    }))
                                    .child(
                                        text(12., 16., 500., "--text-link").child("Clear sound"),
                                    ),
                            )
                        })
                        .when(confetti.is_some(), |row| {
                            row.child(
                                div()
                                    .id("shop-gift-clear-confetti")
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if let Some(c) = this.shop.fiat_checkout.as_mut() {
                                            c.confetti = None;
                                        }
                                        cx.notify();
                                    }))
                                    .child(
                                        text(12., 16., 500., "--text-link").child("Clear confetti"),
                                    ),
                            )
                        }),
                )
            });

        let message_section = div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(text(16., 20., 500., "--text-strong").child(dc_intl::t("B3miE8")))
            .child(
                div()
                    .id("shop-gift-message-box")
                    .relative()
                    .h(px(136.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(color(if msg_focused {
                        "--text-link"
                    } else {
                        "--border-subtle"
                    }))
                    .bg(color("--background-base-lowest"))
                    .overflow_hidden()
                    .cursor_text()
                    .when_some(msg_editor, |box_div, editor| {
                        let focus_target = editor.clone();
                        box_div
                            .on_click(cx.listener(move |_, _, window, cx| {
                                window.focus(
                                    &gpui::Focusable::focus_handle(focus_target.read(cx), cx),
                                    cx,
                                );
                            }))
                            .child(
                                div()
                                    .px(px(14.))
                                    .pt(px(12.))
                                    .pb(px(30.))
                                    .size_full()
                                    .child(editor),
                            )
                    })
                    .child(
                        div()
                            .absolute()
                            .right(px(14.))
                            .bottom(px(10.))
                            .child(
                                text(
                                    14.,
                                    18.,
                                    600.,
                                    if chars_left >= 0 {
                                        "--text-default"
                                    } else {
                                        "--text-feedback-critical"
                                    },
                                )
                                .child(format!("{chars_left}")),
                            ),
                    ),
            );

        let shop_sku = product.sku_id.clone();
        let your_gift_section = div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(text(16., 20., 500., "--text-strong").child(dc_intl::t("PpoJzt")))
            .child(
                div()
                    .rounded(px(12.))
                    .border_1()
                    .border_color(color(if recipient_owns {
                        "--status-danger"
                    } else {
                        "--checkbox-border-default"
                    }))
                    .bg(color(if recipient_owns {
                        "--background-feedback-mod-critical"
                    } else {
                        "--opacity-blurple-8"
                    }))
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .px(px(16.))
                            .py(px(12.))
                            .flex()
                            .items_center()
                            .child(gift_thumb)
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .pl(px(10.))
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.))
                                    .child(
                                        text(16., 20., 600., "--text-strong")
                                            .truncate()
                                            .child(product.name.clone()),
                                    )
                                    .when_some(subtitle, |col, sub| {
                                        col.child(
                                            text(12., 16., 500., "--text-default")
                                                .truncate()
                                                .child(sub),
                                        )
                                    }),
                            )
                            .when(!price_text.is_empty(), |row| {
                                row.child(
                                    div()
                                        .flex_none()
                                        .pl(px(12.))
                                        .child(
                                            text(16., 20., 600., "--text-strong").child(price_text),
                                        ),
                                )
                            }),
                    )
                    .when(recipient_owns, |card| {
                        card.child(
                            div()
                                .px(px(16.))
                                .py(px(8.))
                                .border_t_1()
                                .border_color(color("--status-danger"))
                                .bg(color("--background-feedback-mod-critical"))
                                .child(
                                    text(12., 16., 500., "--text-feedback-critical")
                                        .child(dc_intl::t("4kgVqQ")),
                                ),
                        )
                    }),
            )
            .when(from_wishlist, |col| {
                col.child(
                    div()
                        .id("shop-gift-view-in-shop")
                        .mt(px(8.))
                        .mb(px(4.))
                        .self_start()
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.shop_checkout_close_pickers();
                            this.shop.fiat_checkout = None;
                            this.release_gift_box_if_unused(cx);
                            this.shop_open_product(&shop_sku, cx);
                        }))
                        .child(
                            text(14., 18., 500., "--text-brand")
                                .hover(|s| s.underline())
                                .child(dc_intl::t("J82mpK")),
                        ),
                )
            });

        let right_col = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(recipient_section)
            .child(message_section)
            .child(your_gift_section);

        let gifting_banner = self.gifting_banner_row();
        let can_continue = recipient_id.is_some()
            && recipient_id != me_id
            && validity == RecipientValidity::Valid
            && chars_left >= 0;
        let mut next_btn = div()
            .id("shop-gift-next")
            .h(px(40.))
            .px(px(24.))
            .rounded(px(8.))
            .bg(color("--background-brand"))
            .flex()
            .items_center()
            .justify_center()
            .child(text(14., 18., 600., "--white").child(dc_intl::t("XiOHRX")));
        if can_continue {
            next_btn = next_btn
                .cursor_pointer()
                .hover(|s| s.bg(color("--brand-560")))
                .on_click(cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.shop_checkout_close_pickers();
                    if let Some(c) = this.shop.fiat_checkout.as_mut() {
                        c.step = FiatStep::Review;
                        c.error = None;
                    }
                    this.release_gift_box_if_unused(cx);
                    this.shop_checkout_fetch_preview(cx);
                }));
        } else {
            next_btn = next_btn.opacity(0.5);
        }

        let viewport = window.viewport_size();
        let modal_w = (f32::from(viewport.width) - 48.).clamp(320., 960.);
        let pose = crate::ui::motion::modal_pose("shop-checkout");
        let panel = div()
            .id("shop-checkout")
            .parity("shop-checkout")
            .occlude()
            .w(px(modal_w))
            .rounded(px(12.))
            .border_1()
            .border_color(color("--border-subtle"))
            .bg(color("--modal-background"))
            .shadow(vec![super::super::shadow_high()])
            .flex()
            .flex_col()
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .h(px(48.))
                    .flex_none()
                    .px(px(24.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.))
                    .child(text(20., 24., 600., "--text-strong").child(dc_intl::t("JCFN/y")))
                    .child(
                        div()
                            .id("shop-checkout-close")
                            .size(px(28.))
                            .rounded(px(6.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(|style| style.bg(color("--background-mod-subtle")))
                            .on_click(cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                this.shop_checkout_close_pickers();
                                this.shop.fiat_checkout = None;
                                this.release_gift_box_if_unused(cx);
                                cx.notify();
                            }))
                            .child(icon("close", 18., "--interactive-icon-default")),
                    ),
            )
            .child(
                div()
                    .px(px(24.))
                    .pt(px(12.))
                    .pb(px(16.))
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .flex()
                            .items_start()
                            .gap(px(30.))
                            .child(left_col)
                            .child(right_col),
                    )
                    .when_some(gifting_banner, |body, banner| {
                        body.child(div().mt(px(12.)).w_full().flex().flex_col().child(banner))
                    }),
            )
            .child(
                div()
                    .h(px(64.))
                    .flex_none()
                    .px(px(24.))
                    .rounded_b(px(12.))
                    .border_t_1()
                    .border_color(color("--border-subtle"))
                    .bg(color("--background-base-low"))
                    .flex()
                    .items_center()
                    .justify_end()
                    .child(next_btn),
            );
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
                this.shop_escape_checkout(cx);
            }))
            .child(panel.posed(pose))
            .into_any_element()
    }

    fn shop_checkout_review_step(
        &mut self,
        product: &Product,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (
            gift,
            recipient_id,
            payment_source_id,
            payment_open,
            selected_currency,
            currency_open,
            invoice,
            invoice_loading,
            submitting,
            error,
            scroll,
        ) = {
            let Some(c) = self.shop.fiat_checkout.as_ref() else {
                return div().into_any_element();
            };
            (
                c.gift,
                c.recipient_id,
                c.payment_source_id.clone(),
                c.payment_dropdown_open,
                c.currency.clone(),
                c.currency_dropdown_open,
                c.invoice.clone(),
                c.invoice_loading,
                c.submitting,
                c.error.clone(),
                c.scroll.clone(),
            )
        };

        let sources = sources_of(self.nitro.sources.as_ref());
        let selected_source = payment_source_id
            .as_ref()
            .and_then(|id| sources.iter().find(|s| &s.id == id))
            .cloned();
        let selected_method = selected_source
            .as_ref()
            .and_then(|s| checkout_method_for_kind(s.kind));
        let nitro = self.shop_has_nitro();
        let fallback_price = product.fiat_price(nitro);
        let currency = invoice
            .as_ref()
            .map(|i| i.currency.clone())
            .or(selected_currency)
            .or_else(|| fallback_price.as_ref().map(|p| p.currency.clone()))
            .unwrap_or_else(|| "usd".to_owned());

        let (subtotal_text, tax_text, total_text, total_cents) = if let Some(inv) = invoice.as_ref() {
            (
                data::format_minor_amount(inv.display_subtotal(), &inv.currency),
                if inv.tax_inclusive {
                    dc_intl::t("tq+6t/").to_owned()
                } else {
                    data::format_minor_amount(inv.tax, &inv.currency)
                },
                data::format_minor_amount(inv.total, &inv.currency),
                Some(inv.total),
            )
        } else if let Some(price) = fallback_price.as_ref() {
            let amt = price.sale_amount.unwrap_or(price.amount);
            let txt = data::format_minor_amount(amt, &price.currency);
            (txt.clone(), "—".to_owned(), txt, Some(amt))
        } else {
            ("—".to_owned(), "—".to_owned(), "—".to_owned(), None)
        };
        let invoice_discount = invoice.as_ref().and_then(|inv| {
            inv.discount.as_ref().map(|(label, amt)| {
                (
                    label.clone(),
                    format!("-{}", data::format_minor_amount(*amt, &inv.currency)),
                )
            })
        });

        let recipient_name = recipient_id
            .and_then(|uid| self.stores.users.get(&uid))
            .map(user_display);
        let available_currencies = invoice
            .as_ref()
            .map(|i| i.available_currencies.clone())
            .unwrap_or_default();
        let show_currency = should_show_currency_select(&available_currencies, false, false, false);
        let thumb = self.shop_preview(product, "checkout-review", 68., false, true, window, cx);
        let selected_source_row = selected_source
            .as_ref()
            .map(|s| self.payment_source_view(s, false));
        let source_rows: Vec<(PaymentSource, AnyElement)> = if payment_open {
            sources
                .iter()
                .map(|s| (s.clone(), self.payment_source_view(s, false)))
                .collect()
        } else {
            Vec::new()
        };

        let body = div()
            .relative()
            .max_h(px(460.))
            .child(
                div()
                    .id("shop-checkout-review-scroll")
                    .track_scroll(&scroll)
                    .max_h(px(460.))
                    .overflow_y_scroll()
                    .px(px(24.))
                    .pb(px(20.))
                    .flex()
                    .flex_col()
                    .gap(px(14.))
                    .when_some(error, |col, err| {
                        col.child(
                            div()
                                .w_full()
                                .p(px(10.))
                                .rounded(px(8.))
                                .bg(color("--background-feedback-critical"))
                                .border_1()
                                .border_color(color("--status-danger"))
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .child(icon("circle_info", 16., "--text-feedback-critical"))
                                .child(
                                    div()
                                        .flex_1()
                                        .text_size(px(13.))
                                        .text_color(color("--text-feedback-critical"))
                                        .child(err),
                                ),
                        )
                    })
                    .child(
                        div()
                            .p(px(14.))
                            .rounded(px(10.))
                            .border_1()
                            .border_color(color("--border-subtle"))
                            .bg(color("--background-base-lower"))
                            .flex()
                            .flex_col()
                            .gap(px(10.))
                            .child(
                                text(12., 16., 700., "--text-subtle").child(dc_intl::t("eoXh7B")),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(12.))
                                    .child(
                                        div()
                                            .flex_none()
                                            .size(px(68.))
                                            .rounded(px(8.))
                                            .overflow_hidden()
                                            .bg(color("--background-base-lowest"))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .child(thumb),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .flex()
                                            .flex_col()
                                            .gap(px(4.))
                                            .child(
                                                text(15., 20., 600., "--text-strong")
                                                    .child(product.name.clone()),
                                            )
                                            .when_some(recipient_name, |meta, who| {
                                                meta.child(
                                                    text(12., 16., 500., "--text-muted").child(
                                                        format!("{}: {who}", dc_intl::t("xFn72s")),
                                                    ),
                                                )
                                            }),
                                    ),
                            )
                            .child(div().h(px(1.)).bg(color("--border-subtle")))
                            .when_some(
                                (nitro && fallback_price.is_some())
                                    .then(|| {
                                        let orig = product.original_price(true)?;
                                        let curr = fallback_price.as_ref()?;
                                        let orig_amt = orig.sale_amount.unwrap_or(orig.amount);
                                        let curr_amt = curr.sale_amount.unwrap_or(curr.amount);
                                        (orig_amt > curr_amt).then(|| {
                                            let diff = data::format_minor_amount(
                                                orig_amt - curr_amt,
                                                &curr.currency,
                                            );
                                            match product.fiat_discount(true).map(|(_, p)| p) {
                                                Some(p) => format!("-{diff} (-{p}%)"),
                                                None => format!("-{diff}"),
                                            }
                                        })
                                    })
                                    .flatten(),
                                |card, savings| {
                                    card.child(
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
                                                    .items_start()
                                                    .gap(px(6.))
                                                    .child(
                                                        div().flex_none().mt(px(2.)).child(icon(
                                                            "nitro_wheel",
                                                            14.,
                                                            "--text-feedback-positive",
                                                        )),
                                                    )
                                                    .child(
                                                        text(
                                                            13.,
                                                            18.,
                                                            500.,
                                                            "--text-feedback-positive",
                                                        )
                                                        .flex_1()
                                                        .min_w_0()
                                                        .child(dc_intl::t("MPFyJ5")),
                                                    ),
                                            )
                                            .child(
                                                text(13., 18., 600., "--text-feedback-positive")
                                                    .flex_none()
                                                    .whitespace_nowrap()
                                                    .child(savings),
                                            ),
                                    )
                                },
                            )
                            .child(
                                div()
                                    .flex()
                                    .justify_between()
                                    .child(
                                        text(13., 18., 400., "--text-muted")
                                            .child(dc_intl::tr("Subtotal")),
                                    )
                                    .child(
                                        text(13., 18., 500., "--text-default")
                                            .child(subtotal_text),
                                    ),
                            )
                            .when_some(invoice_discount, |card, (label, amount)| {
                                card.child(
                                    div()
                                        .flex()
                                        .items_start()
                                        .justify_between()
                                        .gap(px(12.))
                                        .child(
                                            text(13., 18., 400., "--text-feedback-positive")
                                                .flex_1()
                                                .min_w_0()
                                                .child(label),
                                        )
                                        .child(
                                            text(13., 18., 500., "--text-feedback-positive")
                                                .flex_none()
                                                .whitespace_nowrap()
                                                .child(amount),
                                        ),
                                )
                            })
                            .child(
                                div()
                                    .flex()
                                    .justify_between()
                                    .child(
                                        text(13., 18., 400., "--text-muted")
                                            .child(dc_intl::t("/I8zmP")),
                                    )
                                    .child(
                                        text(13., 18., 500., "--text-default").child(tax_text),
                                    ),
                            )
                            .child(
                                div()
                                    .pt(px(4.))
                                    .border_t_1()
                                    .border_color(color("--border-subtle"))
                                    .flex()
                                    .justify_between()
                                    .child(
                                        text(15., 20., 700., "--text-strong")
                                            .child(dc_intl::t("Zxav97")),
                                    )
                                    .child(text(15., 20., 700., "--text-strong").child(
                                        if invoice_loading {
                                            "Calculating...".to_owned()
                                        } else {
                                            total_text
                                        },
                                    )),
                            ),
                    )
                    .when(show_currency, |col| {
                        col.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(6.))
                                .child(
                                    text(12., 16., 700., "--text-subtle")
                                        .child(dc_intl::t("/AAR02")),
                                )
                                .child(
                                    div()
                                        .id("shop-checkout-currency-select")
                                        .h(px(38.))
                                        .px(px(12.))
                                        .rounded(px(8.))
                                        .border_1()
                                        .border_color(color("--border-subtle"))
                                        .bg(color("--input-background-default"))
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .cursor_pointer()
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            if let Some(c) = this.shop.fiat_checkout.as_mut() {
                                                c.currency_dropdown_open =
                                                    !c.currency_dropdown_open;
                                                c.payment_dropdown_open = false;
                                            }
                                            cx.notify();
                                        }))
                                        .child(
                                            text(13., 18., 500., "--text-strong")
                                                .child(format_currency_option(&currency)),
                                        )
                                        .child(icon(
                                            "clips_chevron_down",
                                            16.,
                                            "--interactive-icon-default",
                                        )),
                                )
                                .when(currency_open, |wrap| {
                                    wrap.child(
                                        div()
                                            .rounded(px(8.))
                                            .border_1()
                                            .border_color(color("--border-subtle"))
                                            .bg(color("--background-surface-highest"))
                                            .p(px(4.))
                                            .flex()
                                            .flex_col()
                                            .children(available_currencies.into_iter().map(|code| {
                                                let label = format_currency_option(&code);
                                                div()
                                                    .id(SharedString::from(format!(
                                                        "shop-checkout-curr-{code}"
                                                    )))
                                                    .px(px(8.))
                                                    .py(px(6.))
                                                    .rounded(px(6.))
                                                    .cursor_pointer()
                                                    .hover(|s| {
                                                        s.bg(color("--background-mod-subtle"))
                                                    })
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        if let Some(c) =
                                                            this.shop.fiat_checkout.as_mut()
                                                        {
                                                            c.currency = Some(code.clone());
                                                            c.currency_dropdown_open = false;
                                                        }
                                                        this.shop_checkout_fetch_preview(cx);
                                                    }))
                                                    .child(
                                                        text(13., 18., 500., "--text-strong")
                                                            .child(label),
                                                    )
                                            })),
                                    )
                                }),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(6.))
                            .child(
                                text(12., 16., 700., "--text-subtle").child(dc_intl::t("u+Cw58")),
                            )
                            .child(match selected_source_row {
                                Some(view) => div()
                                    .id("shop-checkout-payment-select")
                                    .p(px(10.))
                                    .rounded(px(8.))
                                    .border_1()
                                    .border_color(color(if payment_open {
                                        "--text-link"
                                    } else {
                                        "--border-subtle"
                                    }))
                                    .bg(color("--input-background-default"))
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(8.))
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if let Some(c) = this.shop.fiat_checkout.as_mut() {
                                            c.payment_dropdown_open = !c.payment_dropdown_open;
                                            c.currency_dropdown_open = false;
                                        }
                                        cx.notify();
                                    }))
                                    .child(div().flex_1().min_w_0().child(view))
                                    .child(icon(
                                        if payment_open {
                                            "clips_chevron_up"
                                        } else {
                                            "clips_chevron_down"
                                        },
                                        16.,
                                        "--interactive-icon-default",
                                    ))
                                    .into_any_element(),
                                None => div()
                                    .p(px(12.))
                                    .rounded(px(8.))
                                    .border_1()
                                    .border_color(color("--border-subtle"))
                                    .bg(color("--background-base-lower"))
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(8.))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .flex()
                                            .flex_col()
                                            .gap(px(2.))
                                            .child(
                                                text(14., 18., 600., "--text-strong")
                                                    .child(dc_intl::t("eQ2bLp")),
                                            )
                                            .child(
                                                text(12., 16., 400., "--text-muted")
                                                    .child(dc_intl::tr("No payment method saved")),
                                            ),
                                    )
                                    .child(small_button(
                                        "shop-checkout-refresh-methods",
                                        dc_intl::t("wzzjk9").to_owned(),
                                        false,
                                        false,
                                        cx,
                                        |this, _, cx| {
                                            this.refresh_payment_sources();
                                            cx.notify();
                                        },
                                    ))
                                    .into_any_element(),
                            })
                            .when(payment_open, |wrap| {
                                wrap.child(
                                    div()
                                        .rounded(px(8.))
                                        .border_1()
                                        .border_color(color("--border-subtle"))
                                        .bg(color("--background-surface-highest"))
                                        .p(px(6.))
                                        .flex()
                                        .flex_col()
                                        .gap(px(4.))
                                        .children(source_rows.into_iter().map(|(src, view)| {
                                            let sid = src.id.clone();
                                            div()
                                                .id(SharedString::from(format!(
                                                    "shop-checkout-ps-{sid}"
                                                )))
                                                .p(px(8.))
                                                .rounded(px(6.))
                                                .cursor_pointer()
                                                .hover(|s| s.bg(color("--background-mod-subtle")))
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    if let Some(c) =
                                                        this.shop.fiat_checkout.as_mut()
                                                    {
                                                        c.payment_source_id = Some(sid.clone());
                                                        c.payment_dropdown_open = false;
                                                        c.error = None;
                                                    }
                                                    this.shop_checkout_fetch_preview(cx);
                                                }))
                                                .child(view)
                                        }))
                                        .child(
                                            div()
                                                .id("shop-checkout-add-new-method")
                                                .p(px(8.))
                                                .rounded(px(6.))
                                                .border_t_1()
                                                .border_color(color("--border-subtle"))
                                                .cursor_pointer()
                                                .hover(|s| s.bg(color("--background-mod-subtle")))
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    if let Some(c) =
                                                        this.shop.fiat_checkout.as_mut()
                                                    {
                                                        c.payment_dropdown_open = false;
                                                        c.step = FiatStep::AddPaymentHandoff;
                                                        c.error = None;
                                                    }
                                                    this.open_billing_browser_handoff(
                                                        "/billing/payment-sources/create",
                                                    );
                                                    cx.notify();
                                                }))
                                                .child(
                                                    text(13., 18., 600., "--text-link").child(
                                                        format!("+ {}", dc_intl::t("BLu9EI")),
                                                    ),
                                                ),
                                        ),
                                )
                            }),
                    )
                    .child(render_purchase_legal_fine_print(
                        if gift {
                            LegalFinePrintVariant::GiftShop
                        } else {
                            LegalFinePrintVariant::Shop
                        },
                        selected_method,
                        &product.name,
                    )),
            )
            .child(crate::ui::settings::auto_scrollbar(scroll))
            .into_any_element();

        let back_btn: AnyElement = if gift {
            small_button(
                "shop-checkout-review-back",
                dc_intl::t("13/7kX").to_owned(),
                false,
                submitting,
                cx,
                |this, _, cx| {
                    if let Some(c) = this.shop.fiat_checkout.as_mut() {
                        c.step = FiatStep::GiftCustomization;
                        c.error = None;
                    }
                    this.gift_box_begin_open(cx);
                    cx.notify();
                },
            )
        } else {
            div().into_any_element()
        };
        let primary_label = if selected_source.is_none() {
            dc_intl::tr("Add Payment Method").to_owned()
        } else if submitting {
            dc_intl::t("jfKTes").to_owned()
        } else {
            review_cta_label(gift, total_cents).to_owned()
        };
        let buy_btn = small_button(
            "shop-checkout-review-submit",
            primary_label,
            true,
            submitting || invoice_loading,
            cx,
            |this, _, cx| {
                this.shop_checkout_submit(cx);
            },
        );
        let footer = div()
            .w_full()
            .flex()
            .items_center()
            .justify_between()
            .child(back_btn)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .child(payment_modal_lock_badge())
                    .child(buy_btn),
            )
            .into_any_element();

        let header = if gift {
            dc_intl::t("JCFN/y").to_owned()
        } else {
            dc_intl::tr("Checkout").to_owned()
        };
        self.checkout_shell(480., header, body, footer, cx)
    }

    fn shop_checkout_add_payment_step(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let body = div()
            .px(px(24.))
            .py(px(16.))
            .flex()
            .flex_col()
            .gap(px(14.))
            .child(text(14., 20., 400., "--text-default").child(dc_intl::t("xfG7Jp")))
            .child(
                div()
                    .p(px(12.))
                    .rounded(px(8.))
                    .bg(color("--background-base-lower"))
                    .border_1()
                    .border_color(color("--border-subtle"))
                    .child(
                        text(13., 18., 500., "--text-muted")
                            .child("After saving your payment method in Discord Billing, click Refresh below to return to checkout."),
                    ),
            )
            .into_any_element();

        let back = small_button(
            "shop-checkout-addpay-back",
            dc_intl::t("13/7kX").to_owned(),
            false,
            false,
            cx,
            |this, _, cx| {
                if let Some(c) = this.shop.fiat_checkout.as_mut() {
                    c.step = FiatStep::Review;
                }
                cx.notify();
            },
        );
        let open_browser = small_button(
            "shop-checkout-addpay-browser",
            dc_intl::t("4Qvmmj").to_owned(),
            false,
            false,
            cx,
            |this, _, _| {
                this.open_billing_browser_handoff("/billing/payment-sources/create");
            },
        );
        let refresh = small_button(
            "shop-checkout-addpay-refresh",
            dc_intl::t("wzzjk9").to_owned(),
            true,
            false,
            cx,
            |this, _, cx| {
                this.refresh_payment_sources();
                cx.notify();
            },
        );
        let footer = div()
            .w_full()
            .flex()
            .items_center()
            .justify_between()
            .child(back)
            .child(div().flex().gap(px(8.)).child(open_browser).child(refresh))
            .into_any_element();

        self.checkout_shell(
            480.,
            dc_intl::tr("Add Payment Method").to_owned(),
            body,
            footer,
            cx,
        )
    }

    fn shop_checkout_email_auth_step(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let (resent, error) = self
            .shop
            .fiat_checkout
            .as_ref()
            .map(|c| (c.resent_notice, c.error.clone()))
            .unwrap_or((false, None));

        let body = div()
            .px(px(24.))
            .py(px(16.))
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(
                text(14., 20., 400., "--text-default").child(
                    "We just sent a verification email to confirm this purchase. Click the link in your email, then return here to complete your order.",
                ),
            )
            .when(resent, |col| {
                col.child(
                    text(13., 18., 600., "--text-feedback-positive")
                        .child("Verification email resent."),
                )
            })
            .when_some(error, |col, err| {
                col.child(text(13., 18., 500., "--text-feedback-critical").child(err))
            })
            .into_any_element();

        let back = small_button(
            "shop-checkout-email-back",
            dc_intl::t("13/7kX").to_owned(),
            false,
            false,
            cx,
            |this, _, cx| {
                if let Some(c) = this.shop.fiat_checkout.as_mut() {
                    c.step = FiatStep::Review;
                }
                cx.notify();
            },
        );
        let resend = small_button(
            "shop-checkout-email-resend",
            dc_intl::t("WnX4J2").to_owned(),
            false,
            false,
            cx,
            |this, _, cx| {
                this.shop_checkout_resend_email(cx);
            },
        );
        let confirm = small_button(
            "shop-checkout-email-confirm",
            dc_intl::t("ExD0Ng").to_owned(),
            true,
            false,
            cx,
            |this, _, cx| {
                if let Some(c) = this.shop.fiat_checkout.as_mut() {
                    c.step = FiatStep::Review;
                }
                this.shop_checkout_submit(cx);
            },
        );
        let footer = div()
            .w_full()
            .flex()
            .items_center()
            .justify_between()
            .child(back)
            .child(div().flex().gap(px(8.)).child(resend).child(confirm))
            .into_any_element();

        self.checkout_shell(
            480.,
            dc_intl::t("Q03WWV").to_owned(),
            body,
            footer,
            cx,
        )
    }

    fn shop_checkout_auth_step(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let (sku, redirect, error) = self
            .shop
            .fiat_checkout
            .as_ref()
            .map(|c| (c.sku.clone(), c.auth_redirect_url.clone(), c.error.clone()))
            .unwrap_or_default();
        let inner = render_awaiting_authentication_body(
            redirect.as_deref(),
            error.as_deref(),
            cx,
        );
        let body = div().px(px(24.)).child(inner).into_any_element();
        let back = small_button(
            "shop-checkout-auth-back",
            dc_intl::t("13/7kX").to_owned(),
            false,
            false,
            cx,
            |this, _, cx| {
                if let Some(c) = this.shop.fiat_checkout.as_mut() {
                    c.step = FiatStep::Review;
                }
                cx.notify();
            },
        );
        let open_browser = (redirect.is_none() && !sku.is_empty()).then(|| {
            let sku = sku.clone();
            small_button(
                "shop-checkout-auth-browser",
                dc_intl::t("4Qvmmj").to_owned(),
                false,
                false,
                cx,
                move |this, _, _| {
                    this.open_billing_browser_handoff(&format!("/shop#itemSkuId={sku}"));
                },
            )
        });
        let done = small_button(
            "shop-checkout-auth-done",
            dc_intl::tr("Done").to_owned(),
            true,
            false,
            cx,
            |this, _, cx| {
                this.shop.fiat_checkout = None;
                cx.notify();
            },
        );
        let footer = div()
            .w_full()
            .flex()
            .items_center()
            .justify_between()
            .child(back)
            .child(
                div()
                    .flex()
                    .gap(px(8.))
                    .children(open_browser)
                    .child(done),
            )
            .into_any_element();

        self.checkout_shell(
            480.,
            dc_intl::t("C4HYfy").to_owned(),
            body,
            footer,
            cx,
        )
    }

    fn shop_checkout_confirm_gift_step(
        &mut self,
        product: &Product,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (recipient_id, gift_code, copied) = self
            .shop
            .fiat_checkout
            .as_ref()
            .map(|c| (c.recipient_id, c.gift_code.clone(), c.copied_gift_link))
            .unwrap_or((None, None, false));
        let recipient_user = recipient_id.and_then(|uid| self.stores.users.get(&uid).cloned());
        let recipient = recipient_user
            .as_ref()
            .map(user_display)
            .unwrap_or_else(|| "your friend".to_owned());
        let direct_sent = recipient_user.is_some() && gift_code.is_none();
        let art = self.shop_checkout_gift_preview(
            product,
            recipient_user.as_ref(),
            200.,
            "collected",
            window,
            cx,
        );
        let streamer = self.streamer_mode_enabled();
        let gift_url = gift_code
            .as_deref()
            .map(|code| format!("https://discord.gift/{code}"));
        let link_for_dm = gift_url.clone();

        let body = div()
            .px(px(24.))
            .py(px(20.))
            .flex()
            .flex_col()
            .items_center()
            .gap(px(12.))
            .child(
                div()
                    .size(px(200.))
                    .rounded(px(10.))
                    .overflow_hidden()
                    .bg(color("--background-base-lowest"))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(art),
            )
            .child(text(18., 24., 700., "--text-strong").child(if direct_sent {
                format!("Gift sent to {recipient}!")
            } else {
                format!("{} {recipient}!", dc_intl::t("zOmK9N"))
            }))
            .child(text(13., 18., 500., "--text-muted").child(if direct_sent {
                format!("Sent directly to {recipient}'s DM.")
            } else {
                dc_intl::t("/s1xR7").to_owned()
            }))
            .when_some(gift_url, |col, url| {
                let url_copy = url.clone();
                let displayed_url = if streamer {
                    dc_intl::t("0RLn47").to_owned()
                } else {
                    url
                };
                col.child(
                    div()
                        .w_full()
                        .mt(px(4.))
                        .p(px(10.))
                        .rounded(px(8.))
                        .border_1()
                        .border_color(color("--border-subtle"))
                        .bg(color("--background-base-lower"))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .child(
                                    text(11., 14., 700., "--text-subtle")
                                        .child(dc_intl::t("/dG4NA")),
                                )
                                .child(
                                    text(13., 18., 500., if streamer {
                                        "--text-muted"
                                    } else {
                                        "--text-link"
                                    })
                                    .child(displayed_url),
                                ),
                        )
                        .child(small_button(
                            "shop-checkout-copy-gift-link",
                            dc_intl::t(if copied { "XVvPjU" } else { "OpuAlK" }).to_owned(),
                            true,
                            false,
                            cx,
                            move |this, _, cx| {
                                cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                                    url_copy.clone(),
                                ));
                                if let Some(c) = this.shop.fiat_checkout.as_mut() {
                                    c.copied_gift_link = true;
                                }
                                cx.notify();
                            },
                        )),
                )
            })
            .into_any_element();

        let dm_btn = recipient_id.map(|uid| {
            let label = if link_for_dm.is_some() {
                "Send in DM"
            } else {
                "View DM"
            };
            small_button(
                "shop-checkout-gift-dm",
                label.to_owned(),
                false,
                false,
                cx,
                move |this, _, cx| {
                    if let Some(ref url) = link_for_dm {
                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(url.clone()));
                        this.show_success_toast(dc_intl::tr("Link Copied!").to_owned(), cx);
                    }
                    this.shop_checkout_close_pickers();
                    this.shop.fiat_checkout = None;
                    this.shop.modal = None;
                    this.open_dm_with(uid, cx);
                    cx.notify();
                },
            )
        });
        let done = small_button(
            "shop-checkout-gift-done",
            dc_intl::tr("Done").to_owned(),
            true,
            false,
            cx,
            |this, _, cx| {
                this.shop_checkout_close_pickers();
                this.shop.fiat_checkout = None;
                this.shop.modal = None;
                cx.notify();
            },
        );
        let footer = div()
            .w_full()
            .flex()
            .justify_end()
            .gap(px(8.))
            .children(dm_btn)
            .child(done)
            .into_any_element();

        self.checkout_shell(
            480.,
            dc_intl::t("PpoJzt").to_owned(),
            body,
            footer,
            cx,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::settings::payment_sources::kind;
    use serde_json::json;

    #[test]
    fn all_shop_checkout_intl_keys_resolve() {
        for key in [
            "JCFN/y", "W685+b", "QBnNHq", "eQ2bLp", "XiOHRX", "13/7kX", "Kv6Z4I", "xFn72s",
            "R0vK0N", "B3miE8", "ZkOo1U", "aThJz8", "Hl2Ige", "PpoJzt", "4kgVqQ", "ExD0Ng",
            "ouo4FK", "302tKP", "eoXh7B", "/I8zmP", "Zxav97", "u+Cw58", "BLu9EI", "/AAR02",
            "C4HYfy", "xfG7Jp", "4Qvmmj", "eALkIR", "Q03WWV", "zOmK9N", "/s1xR7", "/dG4NA",
            "OpuAlK", "XVvPjU", "wzzjk9", "tq+6t/", "jfKTes", "WnX4J2",
        ] {
            assert!(dc_intl::has_key(key), "missing dc_intl key: {key}");
        }
    }

    #[test]
    fn checkout_method_for_kind_maps_known_types() {
        assert_eq!(checkout_method_for_kind(kind::CARD), Some(CheckoutMethod::Card));
        assert_eq!(checkout_method_for_kind(kind::PAYPAL), Some(CheckoutMethod::PayPal));
        assert_eq!(checkout_method_for_kind(kind::SEPA_DEBIT), Some(CheckoutMethod::Sofort));
        assert_eq!(checkout_method_for_kind(kind::PIX_AUTOMATICO), Some(CheckoutMethod::PixAutomatico));
        assert_eq!(checkout_method_for_kind(999), None);
    }

    #[test]
    fn fiat_checkout_transitions_and_default_source_selection_work() {
        let sources = sources_of(Some(&json!([
            { "id": "ps_bad", "type": 1, "brand": "visa", "last_4": "0000", "invalid": true, "default": true },
            { "id": "ps_ok", "type": 1, "brand": "mastercard", "last_4": "4242", "invalid": false, "default": false }
        ])));
        assert_eq!(
            default_payment_source_id(&sources),
            Some("ps_ok".to_owned())
        );

        let self_checkout = FiatCheckout::new("100".to_owned(), false, Some("ps_ok".to_owned()));
        assert_eq!(self_checkout.step, FiatStep::Review);

        let gift_checkout = FiatCheckout::new("100".to_owned(), true, None);
        assert_eq!(gift_checkout.step, FiatStep::GiftCustomization);
    }
}
