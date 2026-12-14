//! Buying Server Boosts when the account has none free (module 987144 `g` -> module 473161 -> the
//! `GUILD_BOOST_CHECKOUT` tenant of module 141393): the plans the purchase adds and the request its Review button
//! sends, then the new Boosts are applied to the server as `boost_apply` does (`nc`: read the slots, `VA` of
//! module 559201).

use super::{Root, color, modal};
use crate::net::Request;
use dc_state::Id;
use dc_state::premium::{self, Interval, plan_id};
use gpui::{AnyElement, Context, FontWeight, SharedString, Window, div, prelude::*, px, rgba};
use serde_json::{Map, Value, json};

pub(super) const KEY_PREFIX: &str = "boost-purchase:";
const PREVIEW_KEY: &str = "boost-purchase:preview";
const BUY_KEY: &str = "boost-purchase:buy";
const MAX_BOOST_QUANTITY: u64 = 30;

/// The Boost plans (`pW` of module 682901).
const GUILD_PLANS: [u64; 4] = [
    plan_id::MONTH_GUILD,
    plan_id::YEAR_GUILD,
    plan_id::THREE_MONTH_GUILD,
    plan_id::SIX_MONTH_GUILD,
];
/// `Dmq.CANCELED` of module 652215.
const CANCELED: u64 = 3;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct BoostSource {
    pub id: String,
    pub kind: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct BoostPreview {
    pub total: i64,
    pub subtotal: i64,
    pub tax: i64,
    pub currency: String,
}

#[derive(Clone, Debug)]
pub(crate) struct BoostPurchaseModal {
    pub guild: Id,
    pub quantity: u64,
    pub selected_source_id: Option<String>,
    pub preview_loading: bool,
    pub preview: Option<BoostPreview>,
    pub renewal_total: Option<(i64, String)>,
    pub submitting: bool,
    pub uncertain: bool,
    pub error: Option<String>,
    pub purchase_token: String,
    pub last_submit_request: Option<(reqwest::Method, String, Value)>,
}

/// A subscription item as the server sends it: its id when it has one, its plan and quantity.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Item {
    pub id: Option<String>,
    pub plan_id: u64,
    pub quantity: u64,
}

fn read_items(list: &Value) -> Vec<Item> {
    list.as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| {
            Some(Item {
                id: item["id"].as_str().map(str::to_owned),
                plan_id: item["plan_id"].as_str()?.parse().ok()?,
                quantity: item["quantity"].as_u64().unwrap_or(1),
            })
        })
        .collect()
}

/// The items of a subscription record, its pending renewal ones first (`renewalMutations?.items ?? items`).
fn current_items(subscription: &Value) -> Vec<Item> {
    let pending = &subscription["renewal_mutations"]["items"];
    if pending.is_array() {
        read_items(pending)
    } else {
        read_items(&subscription["items"])
    }
}

/// The Boost plan with the same interval as the subscription's premium plan (`getForSkuAndInterval`).
pub(crate) fn guild_plan_for(interval: Interval, count: u32) -> Option<u64> {
    Some(match (interval, count) {
        (Interval::Month, 1) => plan_id::MONTH_GUILD,
        (Interval::Year, 1) => plan_id::YEAR_GUILD,
        (Interval::Month, 3) => plan_id::THREE_MONTH_GUILD,
        (Interval::Month, 6) => plan_id::SIX_MONTH_GUILD,
        _ => return None,
    })
}

/// `eD`: the additional plans after buying `quantity` Boosts.
pub(crate) fn additional_plans(subscription: Option<(&Value, u64)>, quantity: u64) -> Vec<Item> {
    let Some((subscription, guild_plan)) = subscription else {
        return vec![Item {
            id: None,
            plan_id: plan_id::MONTH_GUILD,
            quantity,
        }];
    };
    let additional: Vec<Item> = current_items(subscription)
        .into_iter()
        .filter(|item| GUILD_PLANS.contains(&item.plan_id))
        .collect();
    let held: u64 = if subscription["status"].as_u64() == Some(CANCELED) {
        0
    } else {
        additional.iter().map(|item| item.quantity).sum()
    };
    let total = held + quantity;
    let mut kept: Vec<Item> = additional
        .into_iter()
        .filter(|item| item.plan_id != guild_plan)
        .collect();
    if total > 0 {
        kept.push(Item {
            id: None,
            plan_id: guild_plan,
            quantity: total,
        });
    }
    kept
}

/// `aE` (`eX`) of module 722178: the subscription's premium item and the new additional plans, each taking the id
/// of the subscription item with its plan.
pub(crate) fn merged_items(subscription: &Value, additional: &[Item]) -> Vec<Item> {
    let mut out: Vec<Item> = current_items(subscription)
        .into_iter()
        .filter(|item| !GUILD_PLANS.contains(&item.plan_id))
        .take(1)
        .collect();
    out.extend(additional.iter().cloned());
    let existing = read_items(&subscription["items"]);
    out.into_iter()
        .map(|mut item| {
            if item.id.is_none()
                && let Some(known) = existing.iter().find(|known| known.plan_id == item.plan_id)
            {
                item.id = known.id.clone();
            }
            item
        })
        .collect()
}

fn items_json(items: &[Item]) -> Value {
    Value::Array(
        items
            .iter()
            .map(|item| {
                let mut out = Map::new();
                if let Some(id) = &item.id {
                    out.insert("id".into(), json!(id));
                }
                out.insert("plan_id".into(), json!(item.plan_id.to_string()));
                out.insert("quantity".into(), json!(item.quantity));
                Value::Object(out)
            })
            .collect(),
    )
}

pub(crate) fn preview_subscription_request(
    subscription_id: Option<&str>,
    items: &[Item],
    payment_source_id: Option<&str>,
    currency: &str,
) -> Request {
    let (method, route) = match subscription_id {
        Some(id) => (
            reqwest::Method::PATCH,
            format!("/users/@me/billing/subscriptions/{id}/preview"),
        ),
        None => (
            reqwest::Method::POST,
            "/users/@me/billing/subscriptions/preview".to_owned(),
        ),
    };
    Request::Rest {
        key: Some(PREVIEW_KEY.to_owned()),
        method,
        route,
        body: Some(json!({
            "items": items_json(items),
            "payment_source_id": payment_source_id,
            "currency": currency,
            "apply_entitlements": true,
        })),
    }
}

/// `Ky` for Boosts without a subscription.
pub(crate) fn new_subscription_request(
    items: &[Item],
    source: &BoostSource,
    preview: &BoostPreview,
    renewal: (i64, &str),
    purchase_token: &str,
) -> Request {
    Request::Rest {
        key: Some(BUY_KEY.to_owned()),
        method: reqwest::Method::POST,
        route: "/users/@me/billing/subscriptions".to_owned(),
        body: Some(json!({
            "items": items_json(items),
            "payment_source_id": source.id,
            "payment_source_token": null,
            "return_url": null,
            "currency": preview.currency,
            "gateway_checkout_context": null,
            "purchase_token": purchase_token,
            "expected_invoice_price": { "amount": preview.total, "currency": preview.currency },
            "expected_renewal_price": { "amount": renewal.0, "currency": renewal.1 },
        })),
    }
}

/// `nV` (`ef`) for Boosts added to a subscription.
pub(crate) fn update_subscription_request(
    subscription_id: &str,
    items: &[Item],
    source: &BoostSource,
    currency: &str,
    preview: &BoostPreview,
    renewal: (i64, &str),
    purchase_token: &str,
) -> Request {
    Request::Rest {
        key: Some(BUY_KEY.to_owned()),
        method: reqwest::Method::PATCH,
        route: format!("/users/@me/billing/subscriptions/{subscription_id}"),
        body: Some(json!({
            "payment_source_id": source.id,
            "payment_source_token": null,
            "currency": currency,
            "gateway_checkout_context": null,
            "purchase_token": purchase_token,
            "expected_invoice_price": { "amount": preview.total, "currency": preview.currency },
            "expected_renewal_price": { "amount": renewal.0, "currency": renewal.1 },
            "items": items_json(items),
        })),
    }
}

impl Root {
    fn active_raw_subscription(&self) -> Option<&Value> {
        let sub = self.premium_subscription()?;
        self.nitro
            .subscriptions
            .as_ref()?
            .as_array()?
            .iter()
            .find(|item| item["id"].as_str() == Some(sub.id.as_str()))
    }

    fn boost_guild_plan_for_sub(&self, plan_id: u64) -> Option<u64> {
        if let Some(plan) = self.nitro.plans.iter().find(|p| p.id == plan_id) {
            return guild_plan_for(plan.interval, plan.interval_count);
        }
        let (interval, count) = match plan_id {
            plan_id::YEAR_TIER_0
            | plan_id::YEAR_TIER_1
            | plan_id::YEAR_TIER_2
            | plan_id::YEAR_GUILD => (Interval::Year, 1),
            plan_id::THREE_MONTH_TIER_2 | plan_id::THREE_MONTH_GUILD => (Interval::Month, 3),
            plan_id::SIX_MONTH_GUILD => (Interval::Month, 6),
            _ => (Interval::Month, 1),
        };
        guild_plan_for(interval, count)
    }

    fn valid_boost_sources(&self) -> Vec<super::settings::payment_sources::PaymentSource> {
        super::settings::payment_sources::sources_of(self.nitro.sources.as_ref())
            .into_iter()
            .filter(|s| !s.invalid)
            .collect()
    }

    fn boost_plan_currency_and_unit(&self, plan_id: u64, source_id: Option<&str>) -> (i64, String) {
        if let Some(plan) = self.nitro.plans.iter().find(|p| p.id == plan_id)
            && let Some(price) = plan.price(0, source_id)
        {
            return (price.amount, price.currency);
        }
        (499, "usd".to_owned())
    }

    pub(super) fn open_boost_purchase(&mut self, guild: Id, cx: &mut Context<Self>) {
        #[cfg(not(feature = "capture"))]
        if self.stores.account.email.is_none() {
            self.open_claim_before_purchase(None, None, cx);
            return;
        }
        #[cfg(not(feature = "capture"))]
        if !self.stores.account.verified {
            self.open_verify_email_before_purchase(cx);
            return;
        }
        self.request_nitro();
        let valid = self.valid_boost_sources();
        let default_source = valid
            .iter()
            .find(|s| s.is_default)
            .or_else(|| valid.first())
            .map(|s| s.id.clone());
        self.boost_purchase = Some(BoostPurchaseModal {
            guild,
            quantity: 2,
            selected_source_id: default_source,
            preview_loading: false,
            preview: None,
            renewal_total: None,
            submitting: false,
            uncertain: false,
            error: None,
            purchase_token: super::settings::billing::purchase_token(),
            last_submit_request: None,
        });
        self.boost_purchase_fetch_preview(cx);
        cx.notify();
    }

    pub(super) fn close_boost_purchase(&mut self) {
        self.cancel_rest_captcha_if(&super::rest_captcha::CaptchaContext::BoostPurchase);
        self.boost_purchase = None;
    }

    fn boost_purchase_plan_items(&self, quantity: u64) -> (Option<String>, u64, Vec<Item>) {
        let sub_meta = self.premium_subscription();
        let raw_sub = self.active_raw_subscription();
        if let (Some(sub), Some(raw)) = (sub_meta, raw_sub)
            && let Some(guild_plan) = self.boost_guild_plan_for_sub(sub.plan_id)
        {
            let add = additional_plans(Some((raw, guild_plan)), quantity);
            let items = merged_items(raw, &add);
            return (Some(sub.id), guild_plan, items);
        }
        let items = additional_plans(None, quantity);
        (None, plan_id::MONTH_GUILD, items)
    }

    pub(super) fn boost_purchase_fetch_preview(&mut self, cx: &mut Context<Self>) {
        let Some(modal) = self.boost_purchase.as_ref() else {
            return;
        };
        let qty = modal.quantity.clamp(1, MAX_BOOST_QUANTITY);
        let src_id = modal.selected_source_id.clone();
        let (sub_id, guild_plan, items) = self.boost_purchase_plan_items(qty);
        let currency = self
            .premium_subscription()
            .and_then(|s| s.currency)
            .or_else(|| {
                self.boost_purchase
                    .as_ref()
                    .and_then(|m| m.preview.as_ref().map(|p| p.currency.clone()))
            })
            .unwrap_or_else(|| self.boost_plan_currency_and_unit(guild_plan, src_id.as_deref()).1);
        if let Some(m) = self.boost_purchase.as_mut() {
            m.preview_loading = true;
            m.error = None;
        }
        let _ = self.requests.send(preview_subscription_request(
            sub_id.as_deref(),
            &items,
            src_id.as_deref(),
            &currency,
        ));
        cx.notify();
    }

    pub(super) fn boost_purchase_submit(&mut self, cx: &mut Context<Self>) {
        let valid_sources = self.valid_boost_sources();
        let (qty, src_id, preview_opt, renewal_opt, token) = match self.boost_purchase.as_ref() {
            Some(m) => {
                if m.submitting || m.preview_loading || m.uncertain {
                    return;
                }
                (
                    m.quantity.clamp(1, MAX_BOOST_QUANTITY),
                    m.selected_source_id.clone(),
                    m.preview.clone(),
                    m.renewal_total.clone(),
                    m.purchase_token.clone(),
                )
            }
            None => return,
        };
        let source = src_id
            .as_deref()
            .and_then(|id| valid_sources.iter().find(|s| s.id == id))
            .or_else(|| valid_sources.iter().find(|s| s.is_default))
            .or_else(|| valid_sources.first())
            .cloned();
        let Some(source) = source else {
            self.open_billing_browser_handoff("/billing/guild-boost");
            cx.notify();
            return;
        };
        if !super::shop::data::supports_direct_purchase(source.kind) {
            self.open_billing_browser_handoff("/billing/guild-boost");
            cx.notify();
            return;
        }
        let (sub_id, guild_plan, items) = self.boost_purchase_plan_items(qty);
        let preview = preview_opt.unwrap_or_else(|| {
            let (unit_amt, cur) = self.boost_plan_currency_and_unit(guild_plan, Some(&source.id));
            let total = unit_amt * qty as i64;
            BoostPreview {
                total,
                subtotal: total,
                tax: 0,
                currency: cur,
            }
        });
        let renewal_pair = renewal_opt
            .as_ref()
            .map(|(amt, cur)| (*amt, cur.as_str()))
            .unwrap_or((preview.total, preview.currency.as_str()));
        let boost_source = BoostSource {
            id: source.id,
            kind: source.kind,
        };
        let req = match sub_id.as_deref() {
            Some(id) => update_subscription_request(
                id,
                &items,
                &boost_source,
                &preview.currency,
                &preview,
                renewal_pair,
                &token,
            ),
            None => new_subscription_request(
                &items,
                &boost_source,
                &preview,
                renewal_pair,
                &token,
            ),
        };
        let saved_req = match &req {
            Request::Rest {
                method,
                route,
                body: Some(req_body),
                ..
            } => Some((method.clone(), route.clone(), req_body.clone())),
            _ => None,
        };
        if let Some(m) = self.boost_purchase.as_mut() {
            m.submitting = true;
            m.error = None;
            m.last_submit_request = saved_req;
        }
        let _ = self.requests.send(req);
        cx.notify();
    }

    pub(super) fn boost_purchase_fetched(
        &mut self,
        key: &str,
        report: &Value,
        cx: &mut Context<Self>,
    ) -> bool {
        if !key.starts_with(KEY_PREFIX) {
            return false;
        }
        let ok = report["ok"] == true;
        let status = report["status"].as_u64().unwrap_or(0) as u16;
        let body = &report["body"];

        if key == PREVIEW_KEY {
            if let Some(m) = self.boost_purchase.as_mut() {
                m.preview_loading = false;
                if ok {
                    let currency = body["currency"]
                        .as_str()
                        .unwrap_or("usd")
                        .to_owned();
                    let subtotal = body["subtotal"].as_i64().unwrap_or(0);
                    let tax = body["tax"].as_i64().unwrap_or(0);
                    let total = body["total"].as_i64().unwrap_or(subtotal + tax);
                    m.preview = Some(BoostPreview {
                        total,
                        subtotal,
                        tax,
                        currency: currency.clone(),
                    });
                    let renewal = &body["renewal_invoice_preview"];
                    if let Some(r_total) = renewal["total"].as_i64() {
                        let r_cur = renewal["currency"]
                            .as_str()
                            .unwrap_or(&currency)
                            .to_owned();
                        m.renewal_total = Some((r_total, r_cur));
                    } else {
                        m.renewal_total = None;
                    }
                }
            }
            cx.notify();
            return true;
        }

        if key == BUY_KEY {
            if !ok
                && let Some((challenge, invalid_retry)) =
                    super::rest_captcha::parse_captcha_response(report)
                && let Some((method, route, req_body)) = self
                    .boost_purchase
                    .as_ref()
                    .and_then(|m| m.last_submit_request.clone())
            {
                if let Some(m) = self.boost_purchase.as_mut() {
                    m.submitting = true;
                    m.error = None;
                }
                self.open_rest_captcha(
                    challenge,
                    super::rest_captcha::PendingRestRequest {
                        key: BUY_KEY.to_owned(),
                        method,
                        route,
                        body: Some(req_body),
                        rest_context: None,
                        context: super::rest_captcha::CaptchaContext::BoostPurchase,
                    },
                    super::rest_captcha::invalid_retry_note(invalid_retry),
                    cx,
                );
                return true;
            }
            if let Some(m) = self.boost_purchase.as_mut() {
                m.last_submit_request = None;
            }
            if ok {
                let guild = self.boost_purchase.take().map(|m| m.guild);
                self.refresh_boost_slots();
                self.refresh_subscriptions();
                self.refresh_payments();
                if let Some(guild) = guild {
                    self.boost_this_server(guild, cx);
                }
                cx.notify();
                return true;
            }
            let uncertain = status == 0 || status >= 500;
            let parsed = super::shop::data::parse_purchase_error(status, body);
            let mut auth_url: Option<String> = None;
            if let Some(m) = self.boost_purchase.as_mut() {
                m.submitting = false;
                if uncertain {
                    m.uncertain = true;
                }
                m.error = Some(match parsed {
                    super::shop::data::PurchaseError::EmailVerificationRequired => {
                        "Please verify your email address before buying Boosts.".to_owned()
                    }
                    super::shop::data::PurchaseError::RequiresAuthentication { redirect_url } => {
                        auth_url = redirect_url;
                        "Additional payment authentication is required. Complete verification in your browser.".to_owned()
                    }
                    super::shop::data::PurchaseError::Message(msg) => msg,
                });
            }
            #[cfg(not(feature = "capture"))]
            if let Some(url) = auth_url {
                cx.open_url(&url);
            }
            #[cfg(feature = "capture")]
            let _ = auth_url;
            cx.notify();
            return true;
        }
        false
    }

    pub(super) fn boost_purchase_layer(
        &self,
        _window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let modal_state = self.boost_purchase.as_ref()?;
        let guild_name = self
            .stores
            .guild(modal_state.guild)
            .map(|g| g.name.clone())
            .unwrap_or_else(|| "this server".to_owned());
        let valid_sources = self.valid_boost_sources();
        let selected_source = modal_state
            .selected_source_id
            .as_deref()
            .and_then(|id| valid_sources.iter().find(|s| s.id == id))
            .or_else(|| valid_sources.iter().find(|s| s.is_default))
            .or_else(|| valid_sources.first())
            .cloned();
        let hide_pii = self.streamer_hides_personal();
        let payment_label = selected_source
            .as_ref()
            .map(|src| super::settings::payment_sources::picker_option_label(src, hide_pii))
            .unwrap_or_else(|| "No payment method on file (continue in browser)".to_owned());
        let next_source_id = selected_source.as_ref().and_then(|cur| {
            let idx = valid_sources.iter().position(|s| s.id == cur.id)?;
            valid_sources
                .get((idx + 1) % valid_sources.len())
                .map(|s| s.id.clone())
        });
        let can_cycle = valid_sources.len() > 1;
        let qty = modal_state.quantity.clamp(1, MAX_BOOST_QUANTITY);
        let (_, guild_plan, _) = self.boost_purchase_plan_items(qty);
        let (fallback_unit, fallback_cur) = self.boost_plan_currency_and_unit(
            guild_plan,
            selected_source.as_ref().map(|s| s.id.as_str()),
        );
        let preview = modal_state.preview.as_ref();
        let cur = preview
            .map(|p| p.currency.as_str())
            .unwrap_or(fallback_cur.as_str());
        let subtotal = preview.map(|p| p.subtotal).unwrap_or(fallback_unit * qty as i64);
        let tax = preview.map(|p| p.tax).unwrap_or(0);
        let total = preview.map(|p| p.total).unwrap_or(subtotal + tax);

        let body = div()
            .flex()
            .flex_col()
            .gap(px(14.))
            .child(
                div()
                    .text_size(px(14.))
                    .line_height(px(20.))
                    .text_color(color("--text-default"))
                    .child(format!(
                        "You have no unused Boosts. Purchase Boosts to apply to {guild_name}."
                    )),
            )
            .when_some(modal_state.error.clone(), |col, msg| {
                col.child(
                    div()
                        .p(px(10.))
                        .rounded(px(8.))
                        .bg(rgba(0xda373c1a))
                        .border_1()
                        .border_color(color("--text-feedback-critical"))
                        .text_size(px(13.))
                        .line_height(px(18.))
                        .text_color(color("--text-feedback-critical"))
                        .child(msg),
                )
            })
            .when(modal_state.uncertain, |col| {
                col.child(
                    div()
                        .p(px(10.))
                        .rounded(px(8.))
                        .bg(rgba(0xf0b2321a))
                        .border_1()
                        .border_color(color("--status-warning"))
                        .text_size(px(13.))
                        .line_height(px(18.))
                        .text_color(color("--text-default"))
                        .child("Payment status could not be confirmed. Check Billing History before retrying to avoid duplicate charges."),
                )
            })
            .child(
                div()
                    .p(px(12.))
                    .rounded(px(8.))
                    .bg(color("--background-mod-subtle"))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(14.))
                            .font_weight(FontWeight(600.))
                            .text_color(color("--text-strong"))
                            .child("Server Boosts"),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                div()
                                    .id("boost-purchase-dec")
                                    .size(px(28.))
                                    .rounded(px(6.))
                                    .bg(color("--background-base-lower"))
                                    .border_1()
                                    .border_color(color("--border-subtle"))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(px(14.))
                                    .font_weight(FontWeight(700.))
                                    .text_color(color("--text-strong"))
                                    .when(qty <= 1 || modal_state.submitting, |d| {
                                        d.opacity(0.45).cursor_not_allowed()
                                    })
                                    .when(qty > 1 && !modal_state.submitting, |d| {
                                        d.cursor_pointer().on_click(cx.listener(|this, _, _, cx| {
                                            if let Some(m) = this.boost_purchase.as_mut() {
                                                m.quantity = m.quantity.saturating_sub(1).max(1);
                                            }
                                            this.boost_purchase_fetch_preview(cx);
                                        }))
                                    })
                                    .child("-"),
                            )
                            .child(
                                div()
                                    .min_w(px(28.))
                                    .text_center()
                                    .text_size(px(15.))
                                    .font_weight(FontWeight(600.))
                                    .text_color(color("--text-strong"))
                                    .child(qty.to_string()),
                            )
                            .child(
                                div()
                                    .id("boost-purchase-inc")
                                    .size(px(28.))
                                    .rounded(px(6.))
                                    .bg(color("--background-base-lower"))
                                    .border_1()
                                    .border_color(color("--border-subtle"))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(px(14.))
                                    .font_weight(FontWeight(700.))
                                    .text_color(color("--text-strong"))
                                    .when(qty >= MAX_BOOST_QUANTITY || modal_state.submitting, |d| {
                                        d.opacity(0.45).cursor_not_allowed()
                                    })
                                    .when(qty < MAX_BOOST_QUANTITY && !modal_state.submitting, |d| {
                                        d.cursor_pointer().on_click(cx.listener(|this, _, _, cx| {
                                            if let Some(m) = this.boost_purchase.as_mut() {
                                                m.quantity = (m.quantity + 1).min(MAX_BOOST_QUANTITY);
                                            }
                                            this.boost_purchase_fetch_preview(cx);
                                        }))
                                    })
                                    .child("+"),
                            ),
                    ),
            )
            .child(
                div()
                    .p(px(12.))
                    .rounded(px(8.))
                    .bg(color("--background-base-lower"))
                    .border_1()
                    .border_color(color("--border-subtle"))
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .text_size(px(13.))
                            .text_color(color("--text-muted"))
                            .child(format!("{qty} x Server Boost"))
                            .child(if modal_state.preview_loading {
                                "...".to_owned()
                            } else {
                                premium::format_minor(subtotal, cur)
                            }),
                    )
                    .when(tax > 0, |col| {
                        col.child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .text_size(px(13.))
                                .text_color(color("--text-muted"))
                                .child("Tax")
                                .child(premium::format_minor(tax, cur)),
                        )
                    })
                    .child(div().h(px(1.)).bg(color("--border-subtle")))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .text_size(px(14.))
                            .font_weight(FontWeight(600.))
                            .text_color(color("--text-strong"))
                            .child("Total")
                            .child(if modal_state.preview_loading {
                                "...".to_owned()
                            } else {
                                premium::format_minor(total, cur)
                            }),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .child(
                        div()
                            .id("boost-purchase-source")
                            .flex_1()
                            .min_w(px(0.))
                            .truncate()
                            .text_size(px(13.))
                            .text_color(color("--text-default"))
                            .when(can_cycle, |d| {
                                let next = next_source_id.clone();
                                d.cursor_pointer()
                                    .hover(|s| s.underline())
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if let (Some(m), Some(id)) =
                                            (this.boost_purchase.as_mut(), next.clone())
                                        {
                                            m.selected_source_id = Some(id);
                                        }
                                        this.boost_purchase_fetch_preview(cx);
                                    }))
                            })
                            .child(payment_label),
                    )
                    .child(
                        div()
                            .id("boost-purchase-add-source")
                            .flex_none()
                            .cursor_pointer()
                            .text_size(px(12.))
                            .font_weight(FontWeight(500.))
                            .text_color(color("--text-link"))
                            .hover(|s| s.underline())
                            .child("Add Payment Method")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.open_billing_browser_handoff(
                                    "/billing/payment-sources/create",
                                );
                                cx.notify();
                            })),
                    ),
            )
            .into_any_element();

        let buy_tone = if modal_state.submitting {
            modal::Tone::PrimaryLoading
        } else if modal_state.preview_loading || modal_state.uncertain {
            modal::Tone::PrimaryDisabled
        } else {
            modal::Tone::Primary
        };
        let buy_label = if modal_state.uncertain {
            "Check Billing History".to_owned()
        } else {
            format!("Purchase {qty} Boost{}", if qty == 1 { "" } else { "s" })
        };

        Some(modal::render_over_layers(
            modal::Spec {
                id: "boost-purchase-modal",
                title: SharedString::from("Purchase Server Boosts"),
                subtitle: None,
                body: Some(body),
                buttons: vec![
                    modal::button(
                        "boost-purchase-cancel",
                        "Cancel",
                        modal::Tone::Secondary,
                        |this, _, cx| {
                            this.close_boost_purchase();
                            cx.notify();
                        },
                    ),
                    modal::button("boost-purchase-buy", buy_label, buy_tone, |this, _, cx| {
                        this.boost_purchase_submit(cx);
                    }),
                ],
                close: Box::new(|this, _, cx| {
                    this.close_boost_purchase();
                    cx.notify();
                }),
            },
            cx,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn card() -> BoostSource {
        BoostSource {
            id: "5".into(),
            kind: 1,
        }
    }

    fn preview() -> BoostPreview {
        BoostPreview {
            total: 999,
            subtotal: 999,
            tax: 0,
            currency: "usd".into(),
        }
    }

    fn nitro(status: u64, boosts: u64) -> Value {
        json!({
            "id": "77",
            "status": status,
            "items": [
                {"id": "i1", "plan_id": plan_id::MONTH_TIER_2.to_string(), "quantity": 1},
                {"id": "i2", "plan_id": plan_id::MONTH_GUILD.to_string(), "quantity": boosts},
            ],
        })
    }

    #[test]
    fn additional_plans_follow_module_253390() {
        assert_eq!(
            additional_plans(None, 2),
            vec![Item {
                id: None,
                plan_id: plan_id::MONTH_GUILD,
                quantity: 2
            }]
        );
        let active = nitro(1, 3);
        assert_eq!(
            additional_plans(Some((&active, plan_id::MONTH_GUILD)), 2)[0].quantity,
            5
        );
        // A canceled subscription's Boosts do not count.
        let canceled = nitro(CANCELED, 3);
        assert_eq!(
            additional_plans(Some((&canceled, plan_id::MONTH_GUILD)), 2)[0].quantity,
            2
        );
        assert_eq!(guild_plan_for(Interval::Year, 1), Some(plan_id::YEAR_GUILD));
    }

    #[test]
    fn merged_items_keep_the_premium_item_and_the_item_ids() {
        let active = nitro(1, 3);
        let plans = additional_plans(Some((&active, plan_id::MONTH_GUILD)), 1);
        let items = merged_items(&active, &plans);
        assert_eq!(
            items_json(&items),
            json!([
                {"id": "i1", "plan_id": plan_id::MONTH_TIER_2.to_string(), "quantity": 1},
                {"id": "i2", "plan_id": plan_id::MONTH_GUILD.to_string(), "quantity": 4},
            ])
        );
    }

    #[test]
    fn the_requests_have_the_official_routes_and_bodies() {
        let plans = additional_plans(None, 2);
        let Request::Rest {
            method,
            route,
            body,
            ..
        } = new_subscription_request(&plans, &card(), &preview(), (999, "usd"), "t")
        else {
            panic!("not REST")
        };
        assert_eq!(
            (method.as_str(), route.as_str()),
            ("POST", "/users/@me/billing/subscriptions")
        );
        let body = body.unwrap();
        assert_eq!(
            body["items"],
            json!([{"plan_id": "590665532894740483", "quantity": 2}])
        );
        assert_eq!(
            body["expected_invoice_price"],
            json!({"amount": 999, "currency": "usd"})
        );
        let active = nitro(1, 1);
        let items = merged_items(
            &active,
            &additional_plans(Some((&active, plan_id::MONTH_GUILD)), 1),
        );
        let Request::Rest {
            method,
            route,
            body,
            ..
        } = update_subscription_request(
            "77",
            &items,
            &card(),
            "usd",
            &preview(),
            (1998, "usd"),
            "t",
        )
        else {
            panic!("not REST")
        };
        assert_eq!(
            (method.as_str(), route.as_str()),
            ("PATCH", "/users/@me/billing/subscriptions/77")
        );
        let body = body.unwrap();
        assert_eq!(
            body["items"][1],
            json!({"id": "i2", "plan_id": "590665532894740483", "quantity": 2})
        );
        assert_eq!(body["payment_source_id"], "5");
        assert!(body.get("load_id").is_none());
    }
}
