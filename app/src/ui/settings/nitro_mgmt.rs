//! Nitro Subscription Management (module 488110, 702698, 412314, 456459, 802655) and
//! Subscription Cancellation Preview step (module 347378 + module 95337 group/payments-blocked copy).
//!
//! Renders inside Settings > Subscriptions (`settings/billing.rs`) and modal overlays:
//! - Top payment alert banners: missing payment method (`xFHEMa`), invalid payment method (`j+nuQZ`),
//!   past-due one-time payment (`0nbf/G`), duplicate subscriptions (`6eXiiC`).
//! - Pending plan change notice (`ar1cPl`) & Cancel Plan Change modal (`702698`: `E9kB45`, `frE8KO`).
//! - Referral incentive discount (`53BCd6`/`N43FMx`/`u8bQ1q`) and Churn/Retention discount (`sFO20P`/
//!   `PH7Q+R`/`XIVblY`, `50bA2I`/`3ZiutU`) headers + discount confirmation (`CKSuZJ`/`2Otzti`/`q9Vxu4`/`PZSyRk`).
//! - Nitro Squad / Premium Group Primary (`aFBQ3d`, `NRCfnQ`/`lvnrnb`, `KME8Q6`/`1sNA+Y`, `4flKoC`/`Q++BmO`,
//!   `cfeFEt`/`5+LPUW`, `oqw/KW`, `/a/UoP`, `vc2xys`/`mnt50A`/`1RH5t9`/`/x7DVG`, `Tcmclj`/`oO0EYw`/`EFTJMQ`)
//!   and Member (`xiUjMF`/`2HEyqG`, `mCwdPj`/`wH9NYG`, `IDyd1e`/`8MfYhr`, `Duq8zp`/`MHn/D6`, `NCu2JD`) cards.
//! - Guild Boosting row (`NQ5g/U` Manage Boosts + past-due cancel confirm `LZunzZ`/`FClXh9`).
//! - Payment details block (`Sb6wI1`, `KXQjfc`, `iRzXKd`, `rTk9v/`).
//! - Cancel Nitro PREVIEW modal (`347378`: `LZunzZ`, `ycyeBx`/`+y0Tjy`, `iqhIp4`, red `r3jVZq`,
//!   collapsible `GGn3pp` accordion with `WrFWOV`/`SxKq52`/`jxUJkZ`, `MR4VnX`, `yvUaHi`, `UDop9c`,
//!   `yxFzdO` critical submit).

use super::Root;
use super::client_theme::solid;
use crate::net::Request;
use crate::ui::{color, icon};
use dc_intl::Arg;
use dc_state::premium::{self, PremiumType, Subscription, status};
use gpui::{
    AnyElement, Context, FontWeight, IntoElement, SharedString, div, linear_color_stop,
    linear_gradient, prelude::*, px, rgb, rgba,
};
use serde_json::{Value, json};
use std::borrow::Cow;

pub(in crate::ui) const CANCEL_PREVIEW_KEY: &str = "settings-nitro-cancel-preview";
pub(in crate::ui) const CANCEL_PREVIEW_CONFIRM_KEY: &str = "settings-nitro-cancel-preview-confirm";
pub(in crate::ui) const REDEEM_OFFER_KEY: &str = "settings-nitro-redeem-offer";
const PAUSED: u64 = 8;
const BILLING_RETRY: u64 = 7;
#[allow(dead_code)]
const PAUSE_PENDING: u64 = 9;
const NITRO_HELP_URL: &str = "https://support.discord.com/hc/en-us/articles/115000435108";
const BLOCKED_PAYMENTS_URL: &str = "https://support.discord.com/hc/en-us/articles/4708041338391";

/// Offer state for Nitro cancel discount/retention card (module 816252: `DC+nPC`, `tQvNll`,
/// `h2g1Ia`, `gPzMHa`, `iDFk3v`, `Eq1RHL`, `2gem05`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum DiscountOfferState {
    None,
    Confirming,
    Applied,
}

fn format_bold_runs(key: &str, args: &[(&str, Arg<'_>)]) -> gpui::StyledText {
    let runs = dc_intl::format_runs(key, args);
    let mut text = String::new();
    let mut highlights = Vec::new();
    for (chunk, hook) in runs {
        let start = text.len();
        text.push_str(&chunk);
        if hook.as_deref() == Some("$b") && start < text.len() {
            highlights.push((
                start..text.len(),
                gpui::HighlightStyle {
                    font_weight: Some(FontWeight(700.)),
                    color: Some(color("--text-strong").into()),
                    ..gpui::HighlightStyle::default()
                },
            ));
        }
    }
    gpui::StyledText::new(text).with_highlights(highlights)
}

/// Renders the Nitro cancel / retention discount offer card (`_` of module 816252, CSS `130428`:
/// `.discountOfferContainer_L5ybxx` row with Nitro icon + heading + offer state copy).
pub(super) fn render_discount_offer_card(
    percent: u32,
    num_months: u32,
    discounted_price: &str,
    full_price: &str,
    billing_period: &str,
    is_canceled: bool,
    offer_state: DiscountOfferState,
) -> AnyElement {
    let heading = if is_canceled {
        dc_intl::format(
            "DC+nPC",
            &[
                ("numMonths", Arg::Num(f64::from(num_months))),
                ("discountedPrice", Arg::Str(Cow::Borrowed(discounted_price))),
            ],
        )
    } else {
        dc_intl::format("tQvNll", &[("numMonths", Arg::Num(f64::from(num_months)))])
    };
    let body = match (offer_state, is_canceled) {
        (DiscountOfferState::Applied, true) => format_bold_runs(
            "h2g1Ia",
            &[
                ("numMonths", Arg::Num(f64::from(num_months))),
                ("fullPrice", Arg::Str(Cow::Borrowed(full_price))),
                ("billingPeriod", Arg::Str(Cow::Borrowed(billing_period))),
            ],
        ),
        (DiscountOfferState::Applied, false) => format_bold_runs(
            "gPzMHa",
            &[
                ("numMonths", Arg::Num(f64::from(num_months))),
                ("discountedPrice", Arg::Str(Cow::Borrowed(discounted_price))),
                ("regularPrice", Arg::Str(Cow::Borrowed(full_price))),
            ],
        ),
        (DiscountOfferState::Confirming, true) => format_bold_runs(
            "iDFk3v",
            &[
                ("numMonths", Arg::Num(f64::from(num_months))),
                ("fullPrice", Arg::Str(Cow::Borrowed(full_price))),
                ("billingPeriod", Arg::Str(Cow::Borrowed(billing_period))),
            ],
        ),
        (DiscountOfferState::Confirming, false) => format_bold_runs(
            "Eq1RHL",
            &[
                ("percent", Arg::Num(f64::from(percent))),
                ("numMonths", Arg::Num(f64::from(num_months))),
                ("price", Arg::Str(Cow::Borrowed(full_price))),
            ],
        ),
        (DiscountOfferState::None, _) => format_bold_runs(
            "2gem05",
            &[
                ("percent", Arg::Num(f64::from(percent))),
                ("numMonths", Arg::Num(f64::from(num_months))),
            ],
        ),
    };

    div()
        .p(px(14.))
        .rounded(px(10.))
        .border_1()
        .border_color(color("--border-subtle"))
        .bg(solid("--background-base-lower"))
        .flex()
        .items_start()
        .gap(px(16.))
        .child(
            div()
                .flex_none()
                .size(px(44.))
                .rounded(px(8.))
                .bg(linear_gradient(
                    135.,
                    linear_color_stop(rgba(0x8547c6ff), 0.),
                    linear_color_stop(rgba(0xb845c1ff), 1.),
                ))
                .flex()
                .items_center()
                .justify_center()
                .child(icon("nitro_wheel", 24., "--white")),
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
                        .text_size(px(14.))
                        .line_height(px(18.))
                        .font_weight(FontWeight(600.))
                        .text_color(color("--text-strong"))
                        .child(heading),
                )
                .child(
                    div()
                        .text_size(px(13.))
                        .line_height(px(18.))
                        .text_color(color("--text-muted"))
                        .child(body),
                ),
        )
        .into_any_element()
}

/// Top alert banner kinds in module 488110 (`e1`, `e2`, `e3`, `e7`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SubscriptionAlert {
    MissingPaymentMethod,
    InvalidPaymentMethod,
    OneTimePastDue { days_past_due: i64 },
    DuplicateSubscriptions,
}

/// Member seat row inside a Nitro Squad / Premium Group card (`488110.js` `eA` / `eg`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SquadSeat {
    Owner { name: String, is_you: bool },
    Member { user_id: String, name: String },
    Invited { user_id: String, name: String },
    Available,
}

/// Active discount header variant (`488110.js` `eI` / `eD`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DiscountBanner {
    Referral {
        discounted_price: String,
        full_price: String,
        num_months: u32,
        expiry_date: String,
    },
    ChurnOffer {
        percent: u32,
        discounted_price: String,
        num_months: u32,
        offer_id: String,
    },
    ChurnActive {
        percent: u32,
        regular_price: String,
        num_months: u32,
    },
}

/// Demo / live management overlay state for `488110` + `347378`.
#[derive(Clone, Debug)]
#[allow(dead_code)]
pub(in crate::ui) enum NitroMgmtOverlay {
    /// Standalone preview card showcase (for Alerts / Squad Primary / Squad Member / Discount / Payment Details).
    Showcase { title: String, mode: ShowcaseMode },
    /// `347378` PREVIEW step modal when canceling Nitro while keeping Server Boosts.
    CancelPreview {
        subscription_id: String,
        plan_name: String,
        plan_price: String,
        tier: PremiumType,
        renewal_date: String,
        renewal_rate: Option<String>,
        boost_count: u64,
        boost_price: String,
        yearly: bool,
        kept_items: Vec<Value>,
        details_expanded: bool,
        busy: bool,
        failed: bool,
    },
    /// `702698` Cancel Pending Plan Change confirmation modal (`E9kB45` / `frE8KO`).
    CancelPlanChange {
        subscription_id: String,
        current_plan_name: String,
        pending_plan_name: String,
        effective_date: String,
    },
    /// `412314` / `456459` Churn retention discount confirm & applied modal.
    ClaimDiscount {
        percent: u32,
        offer_id: String,
        applied: bool,
        busy: bool,
        error: Option<String>,
    },
    /// `621031` Change Subscription Payment Method selector + currency picker (with `PATCH /preview` & `{id}`).
    ChangePaymentMethod {
        subscription_id: String,
        sources: Vec<(String, String)>,
        selected_source: Option<String>,
        currencies: Vec<String>,
        selected_currency: String,
        external_url: Option<String>,
        fetch_error: bool,
    },
    /// `760941` Confirm Price Change modal opened by `621031` when preview price/currency changes.
    ConfirmPriceChange {
        subscription_id: String,
        payment_source_id: String,
        new_currency_and_price: String,
    },
    /// `205463` Leave Nitro Squad 2-step cancellation modal (`4e7WtF`, `3kVEg0`, `UFHNtO`,
    /// `3PatSz`, `IrvJHs`, `cQDYKU`, `cY+Oob`, `DELETE /users/@me/billing/subscriptions/{sub}/members/{user}`).
    LeaveSquad {
        subscription_id: String,
        step: u8,
        removing: bool,
    },
    /// `115225` PremiumGroupCancelInviteModal (`U439m2`, `Sv6+Ox`, `2blqtw`, `grjTat`, `VgTgGu`,
    /// `+YO9kw`, `rTU7/z`, `DELETE /users/@me/billing/subscriptions/{sub}/members/{user}/invite`,
    /// error `100125` = invite already accepted).
    CancelSquadInvite {
        subscription_id: String,
        invited_user_id: String,
        invited_user_name: String,
        already_accepted: bool,
        has_error: bool,
        submitting: bool,
    },
    /// `307399` PremiumGroupInviteMembersModal 2-step flow (`Um/7BM`, `qSWXaf`, `wRS8vo`,
    /// `5fZHp3`, `gaamNe`, `nQcM39`, `5tzM9V`, `54lM5y`, `zrtwpV`, `ONaJLH`, `0LHbPc`,
    /// `MIiPur`, `olkQkj`, `Y/oMwY`, `g33r/P`, `aFBQ3d`).
    InviteSquadMembers {
        subscription_id: String,
        step: u8,
        available_seats: usize,
        search_query: String,
        candidates: Vec<SquadInviteCandidate>,
        selected_ids: Vec<String>,
        fetch_error: bool,
        submitting: bool,
        results: Vec<SquadInviteOutcome>,
    },
}

/// Candidate row in module 307399 Step 1 eligible-users picker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::ui) struct SquadInviteCandidate {
    pub user_id: String,
    pub name: String,
    pub username: String,
    pub eligible: bool,
}

/// Per-recipient outcome row in module 307399 Step 2 expressive result screen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::ui) struct SquadInviteOutcome {
    pub user_id: String,
    pub name: String,
    pub is_success: bool,
}

/// Builds `GET /users/@me/billing/subscriptions/{sub_id}/eligible-users` (`470147.EQ`, module 307399).
pub(in crate::ui) fn squad_eligible_users_request(
    sub_id: &str,
    index: usize,
    query: &str,
) -> Request {
    let route = if query.trim().is_empty() {
        format!("/users/@me/billing/subscriptions/{sub_id}/eligible-users?index={index}")
    } else {
        format!(
            "/users/@me/billing/subscriptions/{sub_id}/eligible-users?index={index}&query={}",
            query.trim()
        )
    };
    Request::Rest {
        key: Some(format!("billing:squad-eligible:{sub_id}:{index}")),
        method: reqwest::Method::GET,
        route,
        body: None,
    }
}

/// Builds `POST /users/@me/billing/subscriptions/{sub_id}/invites` (`470147.n2`, module 307399).
pub(in crate::ui) fn squad_send_invites_request(sub_id: &str, user_ids: &[String]) -> Request {
    Request::Rest {
        key: Some(format!("billing:squad-send-invites:{sub_id}")),
        method: reqwest::Method::POST,
        route: format!("/users/@me/billing/subscriptions/{sub_id}/invites"),
        body: Some(json!({ "user_ids": user_ids })),
    }
}

/// Official error code `88001.Hy.BILLING_SUBSCRIPTION_GROUP_INVITE_ALREADY_ACCEPTED` (module 115225).
pub(in crate::ui) const SQUAD_INVITE_ALREADY_ACCEPTED_CODE: u64 = 100_125;

/// Builds `DELETE /users/@me/billing/subscriptions/{sub_id}/members/{invited_user_id}/invite` (`470147.kE`, module 115225).
pub(in crate::ui) fn cancel_squad_invite_request(sub_id: &str, invited_user_id: &str) -> Request {
    Request::Rest {
        key: Some(format!(
            "billing:squad-cancel-invite:{sub_id}:{invited_user_id}"
        )),
        method: reqwest::Method::DELETE,
        route: format!(
            "/users/@me/billing/subscriptions/{sub_id}/members/{invited_user_id}/invite"
        ),
        body: None,
    }
}

/// Builds `DELETE /users/@me/billing/subscriptions/{sub_id}/members/{user_id}` (`470147.oO`, module 205463).
pub(in crate::ui) fn leave_squad_request(sub_id: &str, user_id: &str) -> Request {
    Request::Rest {
        key: Some(format!("billing:squad-leave:{sub_id}")),
        method: reqwest::Method::DELETE,
        route: format!("/users/@me/billing/subscriptions/{sub_id}/members/{user_id}"),
        body: None,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)]
pub(in crate::ui) enum ShowcaseMode {
    AlertsAndPayment,
    SquadPrimary,
    SquadMember,
    DiscountBanner,
}

/// Builds `PATCH /users/@me/billing/subscriptions/{id}/preview` for kept items (`347378.js`).
pub fn cancel_preview_request(sub: &Subscription) -> Request {
    let kept: Vec<Value> = sub
        .renewal_mutations
        .as_ref()
        .map_or(&sub.items, |m| &m.items)
        .iter()
        .filter(|item| premium::plan_premium_type(item.plan_id).is_none())
        .map(|item| json!({"plan_id": item.plan_id.to_string(), "quantity": item.quantity}))
        .collect();
    Request::Rest {
        key: Some(CANCEL_PREVIEW_KEY.to_owned()),
        method: reqwest::Method::PATCH,
        route: format!("/users/@me/billing/subscriptions/{}/preview", sub.id),
        body: Some(json!({
            "items": kept,
            "renewal": true,
        })),
    }
}

/// Builds `POST /users/@me/billing/user-offer/redeem` (`488110.js` / `412314.js`).
pub fn redeem_discount_offer_request(offer_id: &str) -> Request {
    Request::Rest {
        key: Some(REDEEM_OFFER_KEY.to_owned()),
        method: reqwest::Method::POST,
        route: "/users/@me/billing/user-offer/redeem".to_owned(),
        body: Some(json!({ "user_discount_offer_id": offer_id })),
    }
}

/// Evaluates `95337.js` subtitle copy including `is_group_plan` (`MI8Rml`) and `payments_blocked` (Russia: `l+A50F`, `QN7eIt`, `vuSNhj`).
#[allow(dead_code)]
pub fn extended_cancel_subtitle(
    sub_status: u64,
    tier: PremiumType,
    end_date: &str,
    is_group_plan: bool,
    payments_blocked: bool,
) -> (String, String) {
    let title = dc_intl::t(if is_group_plan { "qbDPGM" } else { "LZunzZ" }).to_owned();
    if [status::PAST_DUE, PAUSED, BILLING_RETRY].contains(&sub_status) {
        return (title, dc_intl::t("FClXh9").to_owned());
    }
    if is_group_plan {
        // `MI8Rml`: "Your cancellation will take effect on {endDate}..."
        let body = format_plain(
            "MI8Rml",
            &[
                (
                    "endDate",
                    Arg::When {
                        date: Cow::Borrowed(end_date),
                        time: Cow::Borrowed(""),
                    },
                ),
                (
                    "premiumGroupProductName",
                    Arg::Str(Cow::Borrowed(dc_intl::t("aFBQ3d"))),
                ),
            ],
        );
        return (title, body);
    }
    let key = match (tier, payments_blocked) {
        (PremiumType::Basic, true) => "l+A50F",
        (PremiumType::Basic, false) => "Y6Wfaw",
        (PremiumType::Classic, true) => "QN7eIt",
        (PremiumType::Classic, false) => "X7i9D8",
        (_, true) => "vuSNhj",
        (_, false) => "fCdmNs",
    };
    let when = Arg::When {
        date: Cow::Borrowed(end_date),
        time: Cow::Borrowed(""),
    };
    let body = format_plain(key, &[("date", when)]);
    (title, body)
}

/// Action button labels for `358787.A` / `488110.js` by subscription status & external gateway.
#[allow(dead_code)]
pub fn status_action_labels(sub_status: u64, external: bool) -> Vec<&'static str> {
    if external {
        return vec![dc_intl::t("obRG6Y")]; // "Manage Subscription"
    }
    match sub_status {
        status::CANCELED => vec![dc_intl::t("iIvF2z")], // "Re-subscribe"
        BILLING_RETRY => vec![dc_intl::t("ETE/oC")],    // "Cancel"
        PAUSE_PENDING => vec![dc_intl::t("cM1H0K"), dc_intl::t("TgV5Qf")], // "Cancel Subscription", "Cancel Pause"
        PAUSED => vec![dc_intl::t("jNHWt6"), dc_intl::t("zpi5pg")], // "Cancel or Pause Subscription", "Resume Subscription"
        status::PAST_DUE => vec![dc_intl::t("ETE/oC"), dc_intl::t("LvcUx4")], // "Cancel", "Restore Subscription"
        _ => vec![dc_intl::t("ETE/oC"), dc_intl::t("dylp/7")], // "Cancel", "Switch Plans"
    }
}

/// Renders one `488110` top payment alert banner (`e1`/`e2`/`e3`/`e7`).
pub(super) fn render_subscription_alert(
    alert: &SubscriptionAlert,
    cx: &mut Context<Root>,
) -> AnyElement {
    let (icon_tint, bg_tok, copy, url) = match alert {
        SubscriptionAlert::MissingPaymentMethod => (
            "--status-warning",
            "--background-surface-high",
            dc_intl::t("xFHEMa").to_owned(),
            None,
        ),
        SubscriptionAlert::InvalidPaymentMethod => (
            "--status-danger",
            "--background-surface-high",
            dc_intl::t("j+nuQZ").to_owned(),
            None,
        ),
        SubscriptionAlert::OneTimePastDue { days_past_due } => (
            "--status-warning",
            "--background-surface-high",
            format_plain(
                "0nbf/G",
                &[("daysPastDue", Arg::Num(*days_past_due as f64))],
            ),
            None,
        ),
        SubscriptionAlert::DuplicateSubscriptions => (
            "--status-danger",
            "--background-mod-muted",
            format_plain("6eXiiC", &[]),
            Some(NITRO_HELP_URL),
        ),
    };
    div()
        .id(SharedString::from(format!("nitro-alert-{alert:?}")))
        .w_full()
        .p(px(10.))
        .rounded(px(6.))
        .bg(solid(bg_tok))
        .border_1()
        .border_color(color("--border-subtle"))
        .flex()
        .items_center()
        .gap(px(8.))
        .when_some(url, |el, link| {
            el.cursor_pointer()
                .on_click(cx.listener(move |_, _, _, cx| cx.open_url(link)))
        })
        .child(
            div()
                .flex_none()
                .child(icon("shop_circle_error", 20., icon_tint)),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(px(13.))
                .line_height(px(18.))
                .text_color(color("--text-default"))
                .child(copy),
        )
        .into_any_element()
}

/// Renders the `488110.js` `eA` (Primary) or `eg` (Member) Nitro Squad card.
pub(super) fn render_squad_card(
    is_primary: bool,
    sub_status: u64,
    primary_name: &str,
    end_date: &str,
    seats: &[SquadSeat],
    cx: &mut Context<Root>,
) -> AnyElement {
    let product = dc_intl::t("aFBQ3d"); // "Nitro Squad"
    let accepted = seats
        .iter()
        .filter(|s| matches!(s, SquadSeat::Owner { .. } | SquadSeat::Member { .. }))
        .count();
    let total = seats.len().max(5);
    let end_arg = Arg::When {
        date: Cow::Borrowed(end_date),
        time: Cow::Borrowed(""),
    };
    let (title, body) = if is_primary {
        match sub_status {
            status::CANCELED => (
                dc_intl::t("KME8Q6").to_owned(),
                format_plain(
                    "1sNA+Y",
                    &[
                        ("endDate", end_arg),
                        ("premiumGroupProductName", Arg::Str(Cow::Borrowed(product))),
                    ],
                ),
            ),
            PAUSED => (
                dc_intl::t("4flKoC").to_owned(),
                format_plain(
                    "Q++BmO",
                    &[("premiumGroupProductName", Arg::Str(Cow::Borrowed(product)))],
                ),
            ),
            status::PAST_DUE | status::ACCOUNT_HOLD | BILLING_RETRY => (
                dc_intl::t("cfeFEt").to_owned(),
                format_plain(
                    "5+LPUW",
                    &[
                        ("endDate", end_arg),
                        ("premiumGroupProductName", Arg::Str(Cow::Borrowed(product))),
                    ],
                ),
            ),
            _ => (
                format_plain(
                    "NRCfnQ",
                    &[("premiumGroupProductName", Arg::Str(Cow::Borrowed(product)))],
                ),
                format_plain(
                    "lvnrnb",
                    &[
                        ("premiumGroupProductName", Arg::Str(Cow::Borrowed(product))),
                        ("totalSeats", Arg::Num(total as f64)),
                    ],
                ),
            ),
        }
    } else {
        match sub_status {
            status::CANCELED => (
                dc_intl::t("mCwdPj").to_owned(),
                format_plain("wH9NYG", &[("endDate", end_arg)]),
            ),
            PAUSED => (
                dc_intl::t("IDyd1e").to_owned(),
                format_plain(
                    "8MfYhr",
                    &[("premiumGroupProductName", Arg::Str(Cow::Borrowed(product)))],
                ),
            ),
            status::PAST_DUE | status::ACCOUNT_HOLD | BILLING_RETRY => (
                dc_intl::t("Duq8zp").to_owned(),
                format_plain(
                    "MHn/D6",
                    &[
                        ("endDate", end_arg),
                        ("premiumGroupProductName", Arg::Str(Cow::Borrowed(product))),
                    ],
                ),
            ),
            _ => (
                format_plain(
                    "xiUjMF",
                    &[("premiumGroupProductName", Arg::Str(Cow::Borrowed(product)))],
                ),
                format_plain(
                    "2HEyqG",
                    &[
                        ("premiumGroupProductName", Arg::Str(Cow::Borrowed(product))),
                        ("primaryName", Arg::Str(Cow::Borrowed(primary_name))),
                    ],
                ),
            ),
        }
    };

    let accepted_label = dc_intl::format(
        "/a/UoP",
        &[
            ("usedSeats", Arg::Num(accepted as f64)),
            ("totalSeats", Arg::Num(total as f64)),
        ],
    );
    let can_invite = is_primary
        && sub_status == status::ACTIVE
        && seats.iter().any(|s| matches!(s, SquadSeat::Available));

    let seat_rows = seats.iter().enumerate().map(|(i, seat)| {
        let (label, role_tag, faded, action_label): (String, String, bool, Option<&'static str>) =
            match seat {
                SquadSeat::Owner { name, is_you } => {
                    let tag = if *is_you {
                        format!("{} ({})", dc_intl::t("vc2xys"), dc_intl::t("LuZzxn"))
                    } else {
                        dc_intl::t("vc2xys").to_owned()
                    };
                    (name.clone(), tag, false, None)
                }
                SquadSeat::Member { name, .. } => (
                    name.clone(),
                    dc_intl::t("mnt50A").to_owned(),
                    false,
                    is_primary.then(|| dc_intl::t("N86XcP")),
                ),
                SquadSeat::Invited { name, .. } => (
                    name.clone(),
                    dc_intl::t("1RH5t9").to_owned(),
                    true,
                    is_primary.then(|| dc_intl::t("2blqtw")),
                ),
                SquadSeat::Available => (
                    dc_intl::t("/x7DVG").to_owned(),
                    String::new(),
                    true,
                    can_invite.then(|| dc_intl::t("O15JWp")),
                ),
            };
        div()
            .id(("squad-seat", i))
            .w_full()
            .px(px(8.))
            .py(px(6.))
            .rounded(px(6.))
            .hover(|s| s.bg(color("--background-mod-subtle")))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .when(faded, |s| s.opacity(0.6))
                    .child(
                        div()
                            .flex_none()
                            .size(px(24.))
                            .rounded_full()
                            .bg(color("--background-mod-strong"))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icon("user_check", 13., "--icon-subtle")),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(13.))
                            .font_weight(FontWeight(500.))
                            .text_color(color("--text-strong"))
                            .child(label),
                    )
                    .when(!role_tag.is_empty(), |row| {
                        row.child(
                            div()
                                .flex_none()
                                .text_size(px(12.))
                                .text_color(color("--text-muted"))
                                .child(role_tag),
                        )
                    }),
            )
            .children(action_label.map(|act| {
                let invited_name = match seat {
                    SquadSeat::Invited { name, .. } => Some(name.clone()),
                    _ => None,
                };
                div()
                    .id(("squad-seat-action", i))
                    .flex_none()
                    .px(px(8.))
                    .py(px(3.))
                    .rounded(px(4.))
                    .bg(color("--control-secondary-background-default"))
                    .text_size(px(11.))
                    .font_weight(FontWeight(600.))
                    .text_color(color("--control-secondary-text-default"))
                    .when(invited_name.is_some(), |btn| {
                        let name = invited_name.unwrap_or_default();
                        btn.cursor_pointer()
                            .hover(|s| s.bg(color("--control-secondary-background-hover")))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                let sub_id = this
                                    .nitro
                                    .subscriptions
                                    .as_ref()
                                    .and_then(|v| v.as_array())
                                    .and_then(|arr| arr.first())
                                    .and_then(|s| s["id"].as_str())
                                    .map(str::to_owned)
                                    .unwrap_or_else(|| "squad-sub".to_owned());
                                this.nitro_mgmt_overlay =
                                    Some(NitroMgmtOverlay::CancelSquadInvite {
                                        subscription_id: sub_id,
                                        invited_user_id: format!("invited-{i}"),
                                        invited_user_name: name.clone(),
                                        already_accepted: false,
                                        has_error: false,
                                        submitting: false,
                                    });
                                cx.notify();
                            }))
                    })
                    .child(act)
            }))
    });

    div()
        .w_full()
        .rounded(px(10.))
        .bg(solid("--background-surface-high"))
        .border_1()
        .border_color(color("--border-subtle"))
        .overflow_hidden()
        .flex()
        .flex_col()
        // Header: Nitro Squad + BETA pill
        .child(
            div()
                .px(px(20.))
                .py(px(12.))
                .bg(linear_gradient(
                    90.,
                    linear_color_stop(rgba(0x8547c640), 0.),
                    linear_color_stop(rgba(0xb845c11a), 1.),
                ))
                .border_b_1()
                .border_color(color("--border-muted"))
                .flex()
                .items_center()
                .gap(px(8.))
                .child(icon("nitro_wheel", 18., "--text-brand"))
                .child(
                    div()
                        .text_size(px(15.))
                        .font_weight(FontWeight(700.))
                        .text_color(color("--text-strong"))
                        .child(product),
                )
                .child(
                    div()
                        .px(px(6.))
                        .py(px(1.))
                        .rounded(px(10.))
                        .bg(color("--brand-500"))
                        .text_size(px(10.))
                        .font_weight(FontWeight(700.))
                        .text_color(color("--white"))
                        .child("BETA"),
                ),
        )
        // 2-col body
        .child(
            div()
                .w_full()
                .p(px(20.))
                .flex()
                .gap(px(24.))
                // Left col: status copy + CTA buttons
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .pr(px(16.))
                        .border_r_1()
                        .border_color(color("--border-muted"))
                        .flex()
                        .flex_col()
                        .justify_between()
                        .gap(px(16.))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(8.))
                                .child(
                                    div()
                                        .text_size(px(18.))
                                        .line_height(px(22.))
                                        .font_weight(FontWeight(700.))
                                        .text_color(color("--text-strong"))
                                        .child(title),
                                )
                                .child(
                                    div()
                                        .text_size(px(13.))
                                        .line_height(px(18.))
                                        .text_color(color("--text-muted"))
                                        .child(body),
                                ),
                        )
                        .child(if is_primary {
                            if sub_status == status::CANCELED {
                                div()
                                    .id("squad-resubscribe")
                                    .w_full()
                                    .h(px(36.))
                                    .rounded(px(8.))
                                    .bg(color("--control-primary-background-default"))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(px(14.))
                                    .font_weight(FontWeight(600.))
                                    .text_color(color("--white"))
                                    .child(dc_intl::t("EFTJMQ"))
                                    .into_any_element()
                            } else {
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(8.))
                                    .child(
                                        div()
                                            .id("squad-invite")
                                            .w_full()
                                            .h(px(36.))
                                            .rounded(px(8.))
                                            .bg(color("--control-primary-background-default"))
                                            .when(!can_invite, |s| s.opacity(0.5))
                                            .when(can_invite, |s| {
                                                s.cursor_pointer().on_click(cx.listener(
                                                    |this, _, _, cx| {
                                                        let _ = this.requests.send(
                                                            squad_eligible_users_request(
                                                                "sub_squad",
                                                                0,
                                                                "",
                                                            ),
                                                        );
                                                        this.nitro_mgmt_overlay = Some(
                                                            NitroMgmtOverlay::InviteSquadMembers {
                                                                subscription_id: "sub_squad"
                                                                    .to_owned(),
                                                                step: 1,
                                                                available_seats: 3,
                                                                search_query: String::new(),
                                                                candidates: Vec::new(),
                                                                selected_ids: Vec::new(),
                                                                fetch_error: false,
                                                                submitting: false,
                                                                results: Vec::new(),
                                                            },
                                                        );
                                                        cx.notify();
                                                    },
                                                ))
                                            })
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .text_size(px(14.))
                                            .font_weight(FontWeight(600.))
                                            .text_color(color("--white"))
                                            .child(dc_intl::t("Tcmclj")),
                                    )
                                    .child(
                                        div()
                                            .id("squad-cancel")
                                            .w_full()
                                            .h(px(36.))
                                            .rounded(px(8.))
                                            .bg(color("--control-secondary-background-default"))
                                            .cursor_pointer()
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .text_size(px(14.))
                                            .font_weight(FontWeight(500.))
                                            .text_color(color("--control-secondary-text-default"))
                                            .child(dc_intl::t("oO0EYw")),
                                    )
                                    .into_any_element()
                            }
                        } else {
                            div()
                                .id("squad-leave")
                                .w_full()
                                .h(px(36.))
                                .rounded(px(8.))
                                .bg(color("--control-secondary-background-default"))
                                .cursor_pointer()
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(px(14.))
                                .font_weight(FontWeight(500.))
                                .text_color(color("--control-secondary-text-default"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.nitro_mgmt_overlay = Some(NitroMgmtOverlay::LeaveSquad {
                                        subscription_id: "sub_squad".to_owned(),
                                        step: 1,
                                        removing: false,
                                    });
                                    cx.notify();
                                }))
                                .child(dc_intl::t("NCu2JD"))
                                .into_any_element()
                        }),
                )
                // Right col: Plan members (`oqw/KW` + `/a/UoP`)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(
                                    div()
                                        .text_size(px(14.))
                                        .font_weight(FontWeight(600.))
                                        .text_color(color("--text-strong"))
                                        .child(dc_intl::t("oqw/KW")),
                                )
                                .child(
                                    div()
                                        .text_size(px(12.))
                                        .text_color(color("--text-muted"))
                                        .child(accepted_label),
                                ),
                        )
                        .child(div().flex().flex_col().gap(px(2.)).children(seat_rows)),
                ),
        )
        .into_any_element()
}

/// Renders the `488110.js` `eI` (Referral) or `eD` (Churn/Retention) discount header card.
pub(super) fn render_discount_banner(
    banner: &DiscountBanner,
    cx: &mut Context<Root>,
) -> AnyElement {
    let month_word = dc_intl::t("FPybU7");
    let (eyebrow, title, body, primary_btn, secondary_btn, offer_claim) = match banner {
        DiscountBanner::Referral {
            discounted_price,
            full_price,
            num_months,
            expiry_date,
        } => {
            let exp = format_plain(
                "u8bQ1q",
                &[(
                    "expiryDate",
                    Arg::When {
                        date: Cow::Borrowed(expiry_date),
                        time: Cow::Borrowed(""),
                    },
                )],
            );
            let b = format_plain(
                "N43FMx",
                &[
                    ("discountedPrice", Arg::Str(Cow::Borrowed(discounted_price))),
                    ("billingPeriod", Arg::Str(Cow::Borrowed(month_word))),
                    ("numMonths", Arg::Num(*num_months as f64)),
                    ("fullPrice", Arg::Str(Cow::Borrowed(full_price))),
                ],
            );
            (
                Some(exp),
                dc_intl::t("53BCd6").to_owned(),
                b,
                dc_intl::t("dylp/7").to_owned(),
                Some(dc_intl::t("ETE/oC")),
                None,
            )
        }
        DiscountBanner::ChurnOffer {
            percent,
            discounted_price,
            num_months,
            offer_id,
        } => {
            let t = dc_intl::format("sFO20P", &[("percent", Arg::Num(*percent as f64))]);
            let b = format_plain(
                "PH7Q+R",
                &[
                    ("discountedPrice", Arg::Str(Cow::Borrowed(discounted_price))),
                    ("billingPeriod", Arg::Str(Cow::Borrowed(month_word))),
                    ("numMonths", Arg::Num(*num_months as f64)),
                ],
            );
            let cta = dc_intl::format("XIVblY", &[("percent", Arg::Num(*percent as f64))]);
            (None, t, b, cta, None, Some((*percent, offer_id.clone())))
        }
        DiscountBanner::ChurnActive {
            percent,
            regular_price,
            num_months,
        } => {
            let t = dc_intl::format("50bA2I", &[("percent", Arg::Num(*percent as f64))]);
            let b = format_plain(
                "3ZiutU",
                &[
                    ("percent", Arg::Num(*percent as f64)),
                    ("numMonths", Arg::Num(*num_months as f64)),
                    ("regularPrice", Arg::Str(Cow::Borrowed(regular_price))),
                ],
            );
            (
                None,
                t,
                b,
                dc_intl::t("dylp/7").to_owned(),
                Some(dc_intl::t("ETE/oC")),
                None,
            )
        }
    };
    div()
        .w_full()
        .rounded(px(12.))
        .bg(solid("--background-base-lowest"))
        .border_1()
        .border_color(color("--border-subtle"))
        .overflow_hidden()
        .child(
            div()
                .w_full()
                .p(px(20.))
                .bg(linear_gradient(
                    135.,
                    linear_color_stop(rgba(0x8547c64d), 0.),
                    linear_color_stop(rgba(0xb845c11a), 1.),
                ))
                .flex()
                .flex_col()
                .gap(px(10.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .child(icon("nitro_wheel", 18., "--text-brand"))
                                .child(
                                    div()
                                        .text_size(px(13.))
                                        .font_weight(FontWeight(700.))
                                        .text_color(color("--text-strong"))
                                        .child(dc_intl::t("lpNrPu")),
                                ),
                        )
                        .children(eyebrow.map(|e| {
                            div()
                                .text_size(px(12.))
                                .font_weight(FontWeight(500.))
                                .text_color(color("--text-muted"))
                                .child(e)
                        })),
                )
                .child(div().h(px(1.)).bg(color("--border-subtle")))
                .child(
                    div()
                        .text_size(px(18.))
                        .line_height(px(22.))
                        .font_weight(FontWeight(700.))
                        .text_color(color("--text-strong"))
                        .child(title),
                )
                .child(
                    div()
                        .text_size(px(13.))
                        .line_height(px(18.))
                        .text_color(color("--text-default"))
                        .child(body),
                )
                .child(
                    div()
                        .mt(px(6.))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            div()
                                .id("discount-banner-primary")
                                .h(px(36.))
                                .px(px(16.))
                                .rounded(px(8.))
                                .bg(color("--control-primary-background-default"))
                                .hover(|s| s.bg(color("--control-primary-background-hover")))
                                .cursor_pointer()
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .text_size(px(13.))
                                .font_weight(FontWeight(600.))
                                .text_color(color("--white"))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if let Some((pct, oid)) = offer_claim.clone() {
                                        this.nitro_mgmt_overlay =
                                            Some(NitroMgmtOverlay::ClaimDiscount {
                                                percent: pct,
                                                offer_id: oid,
                                                applied: false,
                                                busy: false,
                                                error: None,
                                            });
                                        cx.notify();
                                    }
                                }))
                                .child(primary_btn),
                        )
                        .children(secondary_btn.map(|lbl| {
                            div()
                                .h(px(36.))
                                .px(px(16.))
                                .rounded(px(8.))
                                .bg(color("--control-secondary-background-default"))
                                .flex()
                                .items_center()
                                .text_size(px(13.))
                                .font_weight(FontWeight(500.))
                                .text_color(color("--control-secondary-text-default"))
                                .child(lbl)
                        })),
                ),
        )
        .into_any_element()
}

/// Renders the `488110.js` Guild Boosting row (`eK`) and bottom Payment Details (`Sb6wI1`/`KXQjfc`/`iRzXKd`).
pub(super) fn render_boost_and_payment_blocks(
    boost_count: u64,
    billing_summary: &str,
    payment_method_label: &str,
    external_gateway: Option<&str>,
    invalid_payment: bool,
) -> AnyElement {
    let pay_heading = if let Some(gw) = external_gateway {
        dc_intl::format(
            "rTk9v/",
            &[("paymentGatewayName", Arg::Str(Cow::Borrowed(gw)))],
        )
    } else {
        dc_intl::t("iRzXKd").to_owned()
    };
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(14.))
        // Guild Boosting row (`eK`)
        .when(boost_count > 0, |col| {
            col.child(
                div()
                    .w_full()
                    .p(px(14.))
                    .rounded(px(8.))
                    .bg(linear_gradient(
                        90.,
                        linear_color_stop(rgb(0x5865f2), 0.),
                        linear_color_stop(rgb(0x8547c6), 1.),
                    ))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(icon("boost_gem", 18., "--white"))
                            .child(
                                div()
                                    .text_size(px(14.))
                                    .font_weight(FontWeight(600.))
                                    .text_color(color("--white"))
                                    .child(format!("{boost_count} Server Boosts")),
                            ),
                    )
                    .child(
                        div()
                            .px(px(12.))
                            .py(px(6.))
                            .rounded(px(6.))
                            .bg(rgba(0xffffff28))
                            .text_size(px(13.))
                            .font_weight(FontWeight(600.))
                            .text_color(color("--white"))
                            // `NQ5g/U`: "Manage Boosts"
                            .child(dc_intl::t("NQ5g/U")),
                    ),
            )
        })
        // Payment section (`Sb6wI1`: "Payment")
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(
                    div()
                        .text_size(px(12.))
                        .font_weight(FontWeight(700.))
                        .text_color(color("--text-muted"))
                        .child(dc_intl::t("Sb6wI1").to_uppercase()),
                )
                .child(
                    div()
                        .w_full()
                        .flex()
                        .gap(px(12.))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .p(px(14.))
                                .rounded(px(8.))
                                .bg(color("--background-mod-subtle"))
                                .border_1()
                                .border_color(color("--border-muted"))
                                .flex()
                                .flex_col()
                                .gap(px(6.))
                                .child(
                                    div()
                                        .text_size(px(12.))
                                        .font_weight(FontWeight(700.))
                                        .text_color(color("--text-strong"))
                                        // `KXQjfc`: "Billing Information"
                                        .child(dc_intl::t("KXQjfc")),
                                )
                                .child(
                                    div()
                                        .text_size(px(13.))
                                        .line_height(px(18.))
                                        .text_color(color("--text-muted"))
                                        .child(billing_summary.to_owned()),
                                ),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .p(px(14.))
                                .rounded(px(8.))
                                .bg(color("--background-mod-subtle"))
                                .border_1()
                                .border_color(if invalid_payment {
                                    color("--status-danger")
                                } else {
                                    color("--border-muted")
                                })
                                .flex()
                                .flex_col()
                                .gap(px(6.))
                                .child(
                                    div()
                                        .text_size(px(12.))
                                        .font_weight(FontWeight(700.))
                                        .text_color(color("--text-strong"))
                                        .child(pay_heading),
                                )
                                .child(
                                    div()
                                        .text_size(px(13.))
                                        .line_height(px(18.))
                                        .text_color(color("--text-default"))
                                        .child(payment_method_label.to_owned()),
                                ),
                        ),
                ),
        )
        .into_any_element()
}

fn format_plain(key: &str, args: &[(&str, Arg<'_>)]) -> String {
    dc_intl::paragraph_runs(key, args)
        .into_iter()
        .map(|para| para.into_iter().map(|(t, _)| t).collect::<String>())
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

impl Root {
    /// Opens the `347378` Cancel Nitro PREVIEW modal for subscriptions keeping Server Boosts.
    pub(super) fn open_cancel_nitro_preview(&mut self, sub: &Subscription, cx: &mut Context<Self>) {
        let _ = self.requests.send(cancel_preview_request(sub));
        let tier = self.cancel_tier();
        let plan_name = premium::tier_display_name(tier)
            .unwrap_or("Nitro")
            .to_owned();
        let renewal_date = sub
            .current_period_end
            .as_deref()
            .and_then(super::billing::medium_date)
            .or_else(|| sub.current_period_end.clone())
            .unwrap_or_else(|| "next billing date".to_owned());
        let active_plan = self.nitro.plans.iter().find(|p| p.id == sub.plan_id);
        let yearly = active_plan.is_some_and(|p| p.is_yearly());
        let period_word = if yearly { "year" } else { "month" };
        let plan_price = active_plan
            .and_then(|_| {
                let sku = premium::plan_sku(sub.plan_id)?;
                let p = self.plan_price(sku, yearly)?.display();
                Some(format!("{p}/{period_word}"))
            })
            .unwrap_or_else(|| format!("$9.99/{period_word}"));
        let kept_items: Vec<Value> = sub
            .renewal_mutations
            .as_ref()
            .map_or(&sub.items, |m| &m.items)
            .iter()
            .filter(|i| premium::plan_premium_type(i.plan_id).is_none())
            .map(|i| json!({ "plan_id": i.plan_id.to_string(), "quantity": i.quantity }))
            .collect();
        let boost_count: u64 = sub
            .items
            .iter()
            .filter(|i| premium::plan_premium_type(i.plan_id).is_none())
            .map(|i| i.quantity)
            .sum();
        self.nitro_mgmt_overlay = Some(NitroMgmtOverlay::CancelPreview {
            subscription_id: sub.id.clone(),
            plan_name,
            plan_price,
            tier,
            renewal_date,
            renewal_rate: None,
            boost_count: boost_count.max(1),
            boost_price: "Calculating...".to_owned(),
            yearly,
            kept_items,
            details_expanded: true,
            busy: false,
            failed: false,
        });
        cx.notify();
    }

    pub(in crate::ui) fn handle_nitro_mgmt_response(
        &mut self,
        key: &str,
        body: &Value,
        cx: &mut Context<Self>,
    ) {
        let (ok, inner) = super::super::unwrap_rest_response(body);
        if key == CANCEL_PREVIEW_KEY {
            if ok
                && let Some(NitroMgmtOverlay::CancelPreview {
                    yearly,
                    renewal_rate,
                    boost_price,
                    ..
                }) = self.nitro_mgmt_overlay.as_mut()
                && let Some(total) = inner["total"].as_i64()
            {
                let currency = inner["currency"].as_str().unwrap_or("usd");
                let formatted = premium::format_currency(total, 2, currency);
                let unit = if *yearly { "year" } else { "month" };
                *boost_price = formatted.clone();
                *renewal_rate = Some(format!("{formatted}/{unit}"));
            }
            cx.notify();
            return;
        }
        if key == CANCEL_PREVIEW_CONFIRM_KEY {
            if ok {
                self.nitro_mgmt_overlay = None;
                self.refresh_subscriptions();
                self.refresh_boost_slots();
                self.show_success_toast("Subscription updated.".to_owned(), cx);
            } else {
                let msg = inner["message"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .map(ToOwned::to_owned)
                    .unwrap_or_else(|| dc_intl::t("5mlOCW").to_owned());
                if let Some(NitroMgmtOverlay::CancelPreview { busy, failed, .. }) =
                    self.nitro_mgmt_overlay.as_mut()
                {
                    *busy = false;
                    *failed = true;
                } else {
                    self.put_app_toast(msg, false, cx);
                }
            }
            cx.notify();
            return;
        }
        if key == REDEEM_OFFER_KEY {
            if let Some(NitroMgmtOverlay::ClaimDiscount {
                applied,
                busy,
                error,
                ..
            }) = self.nitro_mgmt_overlay.as_mut()
            {
                *busy = false;
                if ok {
                    *applied = true;
                    *error = None;
                    self.refresh_subscriptions();
                    self.show_success_toast("Discount applied!".to_owned(), cx);
                } else {
                    *error = Some(
                        inner["message"]
                            .as_str()
                            .filter(|s| !s.is_empty())
                            .map(ToOwned::to_owned)
                            .unwrap_or_else(|| dc_intl::t("5mlOCW").to_owned()),
                    );
                }
            }
            cx.notify();
        }
    }

    /// Renders `488110` / `347378` / `702698` / `412314` overlay modal when open.
    pub(in crate::ui) fn nitro_mgmt_overlay_layer(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let overlay = self.nitro_mgmt_overlay.as_ref()?;
        let card: AnyElement = match overlay {
            NitroMgmtOverlay::CancelPreview {
                subscription_id,
                plan_name,
                plan_price,
                tier,
                renewal_date,
                renewal_rate,
                boost_count,
                boost_price,
                yearly,
                kept_items,
                details_expanded,
                busy,
                failed,
            } => {
                let kept_for_submit = kept_items.clone();
                let sub_id = subscription_id.clone();
                let date_arg = Arg::When {
                    date: Cow::Borrowed(renewal_date),
                    time: Cow::Borrowed(""),
                };
                let subtitle = if let Some(rate) = renewal_rate.as_deref() {
                    format_plain(
                        "ycyeBx",
                        &[
                            ("renewalDate", date_arg),
                            ("rate", Arg::Str(Cow::Borrowed(rate))),
                        ],
                    )
                } else {
                    format_plain("+y0Tjy", &[("renewalDate", date_arg)])
                };
                let canceled_label = dc_intl::format(
                    "r3jVZq",
                    &[("planName", Arg::Str(Cow::Borrowed(plan_name)))],
                );
                let recurring_label = dc_intl::t(if *yearly { "SxKq52" } else { "WrFWOV" });
                let renews_sub = format_plain(
                    "MR4VnX",
                    &[(
                        "renewalDate",
                        Arg::When {
                            date: Cow::Borrowed(renewal_date),
                            time: Cow::Borrowed(""),
                        },
                    )],
                );
                let tier_name = premium::tier_display_name(*tier).unwrap_or("Nitro");
                let confirm_cta = dc_intl::format(
                    "yxFzdO",
                    &[("planPremiumType", Arg::Str(Cow::Borrowed(tier_name)))],
                );
                let boost_tip = format_plain("UDop9c", &[]);
                let is_busy = *busy;
                let expanded = *details_expanded;
                let _unused_fallback = (
                    dc_intl::t("jxUJkZ"),
                    dc_intl::t("9yHcmL"),
                    BLOCKED_PAYMENTS_URL,
                );

                div()
                    .id("cancel-nitro-preview-modal")
                    .w(px(500.))
                    .rounded(px(12.))
                    .bg(solid("--background-surface-high"))
                    .border_1()
                    .border_color(color("--border-subtle"))
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .p(px(24.))
                            .flex()
                            .flex_col()
                            .gap(px(14.))
                            .child(
                                div()
                                    .text_size(px(20.))
                                    .font_weight(FontWeight(700.))
                                    .text_color(color("--text-strong"))
                                    // `LZunzZ`: "Confirm cancellation"
                                    .child(dc_intl::t("LZunzZ")),
                            )
                            .child(
                                div()
                                    .text_size(px(14.))
                                    .line_height(px(20.))
                                    .text_color(color("--text-default"))
                                    .child(subtitle),
                            )
                            // Subscription Updates table (`iqhIp4`, `table_Atpnal`)
                            .child(
                                div()
                                    .p(px(14.))
                                    .rounded(px(8.))
                                    .bg(color("--background-mod-subtle"))
                                    .border_1()
                                    .border_color(color("--border-muted"))
                                    .flex()
                                    .flex_col()
                                    .gap(px(10.))
                                    .child(
                                        div()
                                            .text_size(px(14.))
                                            .font_weight(FontWeight(600.))
                                            .text_color(color("--text-strong"))
                                            .child(dc_intl::t("iqhIp4")),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .text_size(px(13.))
                                            .font_weight(FontWeight(500.))
                                            .text_color(color("--text-feedback-critical"))
                                            .child(canceled_label)
                                            .child(plan_price.clone()),
                                    )
                                    .child(div().h(px(1.)).bg(color("--border-muted")))
                                    // Collapsible Subscription details accordion (`GGn3pp`)
                                    .child(
                                        div()
                                            .p(px(12.))
                                            .rounded(px(10.))
                                            .border_1()
                                            .border_color(color("--border-subtle"))
                                            .flex()
                                            .flex_col()
                                            .gap(px(10.))
                                            .child(
                                                div()
                                                    .id("cancel-preview-accordion")
                                                    .cursor_pointer()
                                                    .flex()
                                                    .items_center()
                                                    .justify_between()
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        if let Some(
                                                            NitroMgmtOverlay::CancelPreview {
                                                                details_expanded,
                                                                ..
                                                            },
                                                        ) = this.nitro_mgmt_overlay.as_mut()
                                                        {
                                                            *details_expanded = !*details_expanded;
                                                            cx.notify();
                                                        }
                                                    }))
                                                    .child(
                                                        div()
                                                            .text_size(px(13.))
                                                            .font_weight(FontWeight(600.))
                                                            .text_color(color("--text-strong"))
                                                            .child(dc_intl::t("GGn3pp")),
                                                    )
                                                    .child(icon(
                                                        "chevron_down",
                                                        14.,
                                                        "--icon-subtle",
                                                    )),
                                            )
                                            .when(expanded, |acc| {
                                                acc.child(
                                                    div()
                                                        .flex()
                                                        .items_center()
                                                        .justify_between()
                                                        .text_size(px(13.))
                                                        .text_color(color("--text-default"))
                                                        .child(format!(
                                                            "{boost_count}x Server Boost"
                                                        ))
                                                        .child(boost_price.clone()),
                                                )
                                                .child(
                                                    div()
                                                        .text_size(px(11.))
                                                        .line_height(px(15.))
                                                        .text_color(color("--text-muted"))
                                                        .child(boost_tip),
                                                )
                                            })
                                            .child(div().h(px(1.)).bg(color("--border-subtle")))
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_start()
                                                    .justify_between()
                                                    .child(
                                                        div()
                                                            .flex()
                                                            .flex_col()
                                                            .gap(px(2.))
                                                            .child(
                                                                div()
                                                                    .text_size(px(13.))
                                                                    .font_weight(FontWeight(600.))
                                                                    .text_color(color(
                                                                        "--text-strong",
                                                                    ))
                                                                    .child(recurring_label),
                                                            )
                                                            .child(
                                                                div()
                                                                    .text_size(px(11.))
                                                                    .text_color(color(
                                                                        "--text-muted",
                                                                    ))
                                                                    .child(renews_sub),
                                                            ),
                                                    )
                                                    .child(
                                                        div()
                                                            .flex()
                                                            .flex_col()
                                                            .items_end()
                                                            .gap(px(2.))
                                                            .child(
                                                                div()
                                                                    .text_size(px(14.))
                                                                    .font_weight(FontWeight(700.))
                                                                    .text_color(color(
                                                                        "--text-strong",
                                                                    ))
                                                                    .child(boost_price.clone()),
                                                            )
                                                            .child(
                                                                div()
                                                                    .text_size(px(11.))
                                                                    .text_color(color(
                                                                        "--text-muted",
                                                                    ))
                                                                    // `yvUaHi`: "Plus applicable taxes"
                                                                    .child(dc_intl::t("yvUaHi")),
                                                            ),
                                                    ),
                                            ),
                                    ),
                            )
                            .when(*failed, |col| {
                                col.child(
                                    div()
                                        .p(px(10.))
                                        .rounded(px(6.))
                                        .bg(rgba(0xda373c22))
                                        .border_1()
                                        .border_color(color("--status-danger"))
                                        .text_size(px(13.))
                                        .text_color(color("--text-feedback-critical"))
                                        .child(dc_intl::t("5mlOCW")),
                                )
                            }),
                    )
                    .child(
                        div()
                            .px(px(24.))
                            .py(px(16.))
                            .bg(solid("--background-base-lower"))
                            .border_t_1()
                            .border_color(color("--border-subtle"))
                            .flex()
                            .items_center()
                            .justify_end()
                            .gap(px(12.))
                            .child(
                                div()
                                    .id("cancel-preview-keep")
                                    .h(px(38.))
                                    .px(px(16.))
                                    .rounded(px(8.))
                                    .bg(color("--control-secondary-background-default"))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .text_size(px(14.))
                                    .font_weight(FontWeight(500.))
                                    .text_color(color("--control-secondary-text-default"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.nitro_mgmt_overlay = None;
                                        cx.notify();
                                    }))
                                    .child(dc_intl::t("rzVN6j")),
                            )
                            .child(
                                div()
                                    .id("cancel-preview-confirm")
                                    .h(px(38.))
                                    .px(px(18.))
                                    .rounded(px(8.))
                                    .bg(color("--control-critical-primary-background-default"))
                                    .when(!is_busy, |s| s.cursor_pointer())
                                    .when(is_busy, |s| s.opacity(0.6))
                                    .flex()
                                    .items_center()
                                    .text_size(px(14.))
                                    .font_weight(FontWeight(600.))
                                    .text_color(color("--white"))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if !is_busy {
                                            if !sub_id.is_empty() && sub_id != "demo" {
                                                if let Some(NitroMgmtOverlay::CancelPreview {
                                                    busy,
                                                    failed,
                                                    ..
                                                }) = this.nitro_mgmt_overlay.as_mut()
                                                {
                                                    *busy = true;
                                                    *failed = false;
                                                }
                                                let body = if kept_for_submit.is_empty() {
                                                    json!({ "status": 3 })
                                                } else {
                                                    json!({ "items": kept_for_submit })
                                                };
                                                let _ = this.requests.send(Request::Rest {
                                                    key: Some(
                                                        CANCEL_PREVIEW_CONFIRM_KEY.to_owned(),
                                                    ),
                                                    method: reqwest::Method::PATCH,
                                                    route: format!(
                                                        "/users/@me/billing/subscriptions/{sub_id}"
                                                    ),
                                                    body: Some(body),
                                                });
                                                cx.notify();
                                                return;
                                            }
                                            this.nitro_mgmt_overlay = None;
                                            cx.notify();
                                        }
                                    }))
                                    .child(if is_busy {
                                        "Canceling...".to_owned()
                                    } else {
                                        confirm_cta
                                    }),
                            ),
                    )
                    .into_any_element()
            }
            NitroMgmtOverlay::CancelPlanChange {
                subscription_id,
                current_plan_name,
                pending_plan_name,
                effective_date,
            } => {
                let sub_id = subscription_id.clone();
                let body = if current_plan_name.is_empty() {
                    format_plain(
                        "GMp54C",
                        &[
                            ("downgradedPlan", Arg::Str(Cow::Borrowed(pending_plan_name))),
                            ("existingRate", Arg::Str(Cow::Borrowed(effective_date))),
                        ],
                    )
                } else {
                    format_plain(
                        "vx/NZ0",
                        &[
                            ("existingPlan", Arg::Str(Cow::Borrowed(current_plan_name))),
                            ("downgradedPlan", Arg::Str(Cow::Borrowed(pending_plan_name))),
                            ("existingRate", Arg::Str(Cow::Borrowed(effective_date))),
                        ],
                    )
                };
                div()
                    .id("cancel-plan-change-modal")
                    .w(px(440.))
                    .rounded(px(12.))
                    .bg(solid("--background-surface-high"))
                    .border_1()
                    .border_color(color("--border-subtle"))
                    .p(px(24.))
                    .flex()
                    .flex_col()
                    .gap(px(14.))
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .text_size(px(18.))
                            .font_weight(FontWeight(700.))
                            .text_color(color("--text-strong"))
                            .child(dc_intl::t("E9kB45")),
                    )
                    .child(
                        div()
                            .text_size(px(14.))
                            .line_height(px(20.))
                            .text_color(color("--text-default"))
                            .child(body),
                    )
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap(px(10.))
                            .child(
                                div()
                                    .id("cancel-plan-change-nevermind")
                                    .h(px(36.))
                                    .px(px(14.))
                                    .rounded(px(8.))
                                    .bg(color("--control-secondary-background-default"))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .text_size(px(14.))
                                    .text_color(color("--control-secondary-text-default"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.nitro_mgmt_overlay = None;
                                        cx.notify();
                                    }))
                                    .child(dc_intl::t("oEAioF")),
                            )
                            .child(
                                div()
                                    .id("cancel-plan-change-confirm")
                                    .h(px(36.))
                                    .px(px(16.))
                                    .rounded(px(8.))
                                    .bg(color("--control-primary-background-default"))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .text_size(px(14.))
                                    .font_weight(FontWeight(600.))
                                    .text_color(color("--white"))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if !sub_id.is_empty() && sub_id != "demo" {
                                            let _ = this.requests.send(Request::Rest {
                                                key: Some(CANCEL_PREVIEW_CONFIRM_KEY.to_owned()),
                                                method: reqwest::Method::PATCH,
                                                route: format!(
                                                    "/users/@me/billing/subscriptions/{sub_id}"
                                                ),
                                                body: Some(json!({ "renewal_mutations": null })),
                                            });
                                        }
                                        this.nitro_mgmt_overlay = None;
                                        cx.notify();
                                    }))
                                    .child(dc_intl::t("frE8KO")),
                            ),
                    )
                    .into_any_element()
            }
            NitroMgmtOverlay::ClaimDiscount {
                percent,
                offer_id,
                applied,
                busy,
                error,
            } => {
                let pct = *percent;
                let oid = offer_id.clone();
                let is_applied = *applied;
                let is_busy = *busy;
                let err_msg = error.clone();
                let title = if is_applied {
                    dc_intl::t("PZSyRk").to_owned() // "Discount applied!"
                } else {
                    dc_intl::t("CKSuZJ").to_owned() // "Confirm discount"
                };
                let _sub = dc_intl::format("q9Vxu4", &[("percent", Arg::Num(pct as f64))]);
                let offer_state = if is_applied {
                    DiscountOfferState::Applied
                } else {
                    DiscountOfferState::Confirming
                };
                let active_sub = self.premium_subscription();
                let canceled = active_sub.as_ref().is_some_and(|s| s.status == 3);
                let (regular, discounted, period) = active_sub
                    .as_ref()
                    .and_then(|sub| {
                        let plan = self.nitro.plans.iter().find(|p| p.id == sub.plan_id)?;
                        let sku = premium::plan_sku(sub.plan_id)?;
                        let p = self.plan_price(sku, plan.is_yearly())?;
                        let reg = p.display();
                        let disc_amt = (p.amount * (100 - i64::from(pct))) / 100;
                        let disc = premium::format_currency(disc_amt, p.exponent, &p.currency);
                        let iv = if plan.is_yearly() { "year" } else { "month" };
                        Some((reg, disc, iv))
                    })
                    .unwrap_or_else(|| {
                        (
                            "$9.99".to_owned(),
                            premium::format_currency((999 * (100 - i64::from(pct))) / 100, 2, "USD"),
                            "month",
                        )
                    });
                let offer_card = render_discount_offer_card(
                    pct,
                    1,
                    &discounted,
                    &regular,
                    period,
                    canceled,
                    offer_state,
                );
                let _welcome = (
                    dc_intl::t("2Otzti"),
                    dc_intl::t("zl7LZp"),
                    dc_intl::t("zrCzVB"),
                );
                div()
                    .id("claim-discount-modal")
                    .w(px(460.))
                    .rounded(px(12.))
                    .bg(solid("--background-surface-high"))
                    .border_1()
                    .border_color(color("--border-subtle"))
                    .p(px(24.))
                    .flex()
                    .flex_col()
                    .gap(px(14.))
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .text_size(px(20.))
                            .font_weight(FontWeight(700.))
                            .text_color(color("--text-strong"))
                            .child(title),
                    )
                    .child(offer_card)
                    .when_some(err_msg, |col, msg| {
                        col.child(
                            div()
                                .p(px(10.))
                                .rounded(px(6.))
                                .bg(rgba(0xda373c22))
                                .border_1()
                                .border_color(color("--status-danger"))
                                .text_size(px(13.))
                                .text_color(color("--text-feedback-critical"))
                                .child(msg),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap(px(10.))
                            .when(!is_applied, |row| {
                                row.child(
                                    div()
                                        .id("claim-discount-cancel")
                                        .h(px(36.))
                                        .px(px(14.))
                                        .rounded(px(8.))
                                        .bg(color("--control-secondary-background-default"))
                                        .cursor_pointer()
                                        .flex()
                                        .items_center()
                                        .text_size(px(14.))
                                        .text_color(color("--control-secondary-text-default"))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.nitro_mgmt_overlay = None;
                                            cx.notify();
                                        }))
                                        .child(dc_intl::t("zl7LZp")),
                                )
                            })
                            .child(
                                div()
                                    .id("claim-discount-submit")
                                    .h(px(36.))
                                    .px(px(16.))
                                    .rounded(px(8.))
                                    .bg(color("--control-primary-background-default"))
                                    .when(!is_busy, |d| d.cursor_pointer())
                                    .when(is_busy, |d| d.opacity(0.6))
                                    .flex()
                                    .items_center()
                                    .text_size(px(14.))
                                    .font_weight(FontWeight(600.))
                                    .text_color(color("--white"))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if is_applied {
                                            this.nitro_mgmt_overlay = None;
                                        } else if !is_busy {
                                            if let Some(NitroMgmtOverlay::ClaimDiscount {
                                                busy,
                                                error,
                                                ..
                                            }) = this.nitro_mgmt_overlay.as_mut()
                                            {
                                                *busy = true;
                                                *error = None;
                                            }
                                            let _ = this
                                                .requests
                                                .send(redeem_discount_offer_request(&oid));
                                        }
                                        cx.notify();
                                    }))
                                    .child(if is_busy {
                                        "Applying..."
                                    } else if is_applied {
                                        dc_intl::t("BddRzS")
                                    } else {
                                        dc_intl::t("cY+Oob")
                                    }),
                            ),
                    )
                    .into_any_element()
            }
            NitroMgmtOverlay::Showcase { title, mode } => {
                let pending_notice = format_plain(
                    "ar1cPl",
                    &[
                        ("planName", Arg::Str(Cow::Borrowed("Nitro Basic"))),
                        (
                            "date",
                            Arg::When {
                                date: Cow::Borrowed("Dec 20, 2026"),
                                time: Cow::Borrowed(""),
                            },
                        ),
                    ],
                );
                let content: AnyElement = match mode {
                    ShowcaseMode::AlertsAndPayment => div()
                        .flex()
                        .flex_col()
                        .gap(px(10.))
                        .child(render_subscription_alert(
                            &SubscriptionAlert::MissingPaymentMethod,
                            cx,
                        ))
                        .child(render_subscription_alert(
                            &SubscriptionAlert::InvalidPaymentMethod,
                            cx,
                        ))
                        .child(render_subscription_alert(
                            &SubscriptionAlert::OneTimePastDue { days_past_due: 2 },
                            cx,
                        ))
                        .child(render_subscription_alert(
                            &SubscriptionAlert::DuplicateSubscriptions,
                            cx,
                        ))
                        .child(
                            div()
                                .p(px(10.))
                                .rounded(px(6.))
                                .bg(solid("--background-base-lower"))
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(8.))
                                .child(
                                    div()
                                        .text_size(px(13.))
                                        .text_color(color("--text-default"))
                                        .child(pending_notice),
                                )
                                .child(
                                    div()
                                        .text_size(px(13.))
                                        .font_weight(FontWeight(600.))
                                        .text_color(color("--text-link"))
                                        .child(dc_intl::t("ETE/oC")),
                                ),
                        )
                        .child(render_boost_and_payment_blocks(
                            2,
                            "Next renewal: Dec 20, 2026 ($9.99/mo)",
                            "Visa ending in 4242",
                            None,
                            true,
                        ))
                        .into_any_element(),
                    ShowcaseMode::SquadPrimary => {
                        let seats = vec![
                            SquadSeat::Owner {
                                name: "onugeccen".into(),
                                is_you: true,
                            },
                            SquadSeat::Member {
                                user_id: "2".into(),
                                name: "plü".into(),
                            },
                            SquadSeat::Invited {
                                user_id: "3".into(),
                                name: "lawleis".into(),
                            },
                            SquadSeat::Available,
                            SquadSeat::Available,
                        ];
                        render_squad_card(
                            true,
                            status::ACTIVE,
                            "onugeccen",
                            "Dec 20, 2026",
                            &seats,
                            cx,
                        )
                    }
                    ShowcaseMode::SquadMember => {
                        let seats = vec![
                            SquadSeat::Owner {
                                name: "plü".into(),
                                is_you: false,
                            },
                            SquadSeat::Member {
                                user_id: "2".into(),
                                name: "onugeccen".into(),
                            },
                        ];
                        render_squad_card(false, status::ACTIVE, "plü", "Dec 20, 2026", &seats, cx)
                    }
                    ShowcaseMode::DiscountBanner => div()
                        .flex()
                        .flex_col()
                        .gap(px(12.))
                        .child(render_discount_banner(
                            &DiscountBanner::ChurnOffer {
                                percent: 30,
                                discounted_price: "$6.99".into(),
                                num_months: 3,
                                offer_id: "offer_30".into(),
                            },
                            cx,
                        ))
                        .child(render_discount_banner(
                            &DiscountBanner::ChurnActive {
                                percent: 30,
                                regular_price: "$9.99".into(),
                                num_months: 3,
                            },
                            cx,
                        ))
                        .child(render_discount_banner(
                            &DiscountBanner::Referral {
                                discounted_price: "$4.99".into(),
                                full_price: "$9.99".into(),
                                num_months: 2,
                                expiry_date: "Dec 31, 2026".into(),
                            },
                            cx,
                        ))
                        .into_any_element(),
                };
                div()
                    .id("nitro-mgmt-showcase-modal")
                    .w(px(680.))
                    .rounded(px(12.))
                    .bg(solid("--background-surface-high"))
                    .border_1()
                    .border_color(color("--border-subtle"))
                    .p(px(20.))
                    .flex()
                    .flex_col()
                    .gap(px(14.))
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(px(18.))
                                    .font_weight(FontWeight(700.))
                                    .text_color(color("--text-strong"))
                                    .child(SharedString::from(title.clone())),
                            )
                            .child(
                                div()
                                    .id("nitro-mgmt-showcase-close")
                                    .size(px(28.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.nitro_mgmt_overlay = None;
                                        cx.notify();
                                    }))
                                    .child(icon("modal_close", 16., "--icon-subtle")),
                            ),
                    )
                    .child(content)
                    .into_any_element()
            }
            NitroMgmtOverlay::ChangePaymentMethod {
                subscription_id,
                sources,
                selected_source,
                currencies,
                selected_currency,
                external_url,
                fetch_error,
            } => {
                let sub_id = subscription_id.clone();
                let body: AnyElement = if let Some(url) = external_url.clone() {
                    div()
                        .id("change-pm-external")
                        .w_full()
                        .h(px(38.))
                        .rounded(px(8.))
                        .bg(color("--control-secondary-background-default"))
                        .hover(|s| s.bg(color("--control-secondary-background-hover")))
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(14.))
                        .font_weight(FontWeight(600.))
                        .text_color(color("--text-strong"))
                        .child(dc_intl::t("SgX7Ra"))
                        .on_click(cx.listener(move |_, _, _, cx| cx.open_url(&url)))
                        .into_any_element()
                } else if *fetch_error {
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(10.))
                        .child(
                            div()
                                .p(px(12.))
                                .rounded(px(8.))
                                .bg(rgba(0xf23f421a))
                                .border_1()
                                .border_color(color("--status-danger"))
                                .text_size(px(13.))
                                .line_height(px(18.))
                                .text_color(color("--text-default"))
                                .child(dc_intl::t("5mlOCW")),
                        )
                        .child(
                            div()
                                .id("change-pm-retry")
                                .self_start()
                                .h(px(34.))
                                .px(px(14.))
                                .rounded(px(8.))
                                .bg(color("--control-secondary-background-default"))
                                .hover(|s| s.bg(color("--control-secondary-background-hover")))
                                .cursor_pointer()
                                .flex()
                                .items_center()
                                .text_size(px(13.))
                                .font_weight(FontWeight(600.))
                                .text_color(color("--text-strong"))
                                .child(dc_intl::t("5911Lb"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if let Some(NitroMgmtOverlay::ChangePaymentMethod {
                                        fetch_error,
                                        ..
                                    }) = this.nitro_mgmt_overlay.as_mut()
                                    {
                                        *fetch_error = false;
                                    }
                                    cx.notify();
                                })),
                        )
                        .into_any_element()
                } else if sources.is_empty() {
                    div()
                        .id("change-pm-add-empty")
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
                        .child(dc_intl::t("CpOiEO"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.nitro_mgmt_overlay = None;
                            this.open_settings_section("Billing", cx);
                        }))
                        .into_any_element()
                } else {
                    let selected_id = selected_source.clone();
                    let cur_currency = selected_currency.clone();
                    let sub_for_src = sub_id.clone();
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(12.))
                        .when(selected_id.is_none(), |col| {
                            col.child(
                                div()
                                    .text_size(px(13.))
                                    .font_weight(FontWeight(500.))
                                    .text_color(color("--text-muted"))
                                    .child(dc_intl::t("iA5vA1")),
                            )
                        })
                        .children(sources.iter().map(|(sid, label)| {
                            let active = selected_id.as_deref() == Some(sid.as_str());
                            let sid_click = sid.clone();
                            let sub_c = sub_for_src.clone();
                            div()
                                .id(SharedString::from(format!("change-pm-src-{sid}")))
                                .p(px(12.))
                                .rounded(px(8.))
                                .bg(if active {
                                    color("--background-mod-subtle")
                                } else {
                                    solid("--background-base-lower")
                                })
                                .border_1()
                                .border_color(if active {
                                    color("--control-primary-background-default")
                                } else {
                                    color("--border-subtle")
                                })
                                .cursor_pointer()
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(
                                    div()
                                        .text_size(px(14.))
                                        .font_weight(FontWeight(500.))
                                        .text_color(color("--text-strong"))
                                        .child(label.clone()),
                                )
                                .when(active, |row| {
                                    row.child(icon(
                                        "circle_check",
                                        16.,
                                        "--control-primary-background-default",
                                    ))
                                })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    let _ = this.requests.send(crate::net::Request::Rest {
                                        key: Some(format!("billing:sub-preview:{sub_c}")),
                                        method: reqwest::Method::PATCH,
                                        route: format!(
                                            "/users/@me/billing/subscriptions/{sub_c}/preview"
                                        ),
                                        body: Some(serde_json::json!({
                                            "payment_source_id": sid_click,
                                            "renewal": true,
                                            "apply_entitlements": false,
                                        })),
                                    });
                                    if let Some(NitroMgmtOverlay::ChangePaymentMethod {
                                        selected_source,
                                        ..
                                    }) = this.nitro_mgmt_overlay.as_mut()
                                    {
                                        *selected_source = Some(sid_click.clone());
                                    }
                                    cx.notify();
                                }))
                        }))
                        .when(currencies.len() > 1 && selected_id.is_some(), |col| {
                            col.child(
                                div()
                                    .pt(px(4.))
                                    .flex()
                                    .flex_col()
                                    .gap(px(6.))
                                    .child(
                                        div()
                                            .text_size(px(12.))
                                            .font_weight(FontWeight(700.))
                                            .text_color(color("--text-muted"))
                                            .child(dc_intl::t("0YjaXf")),
                                    )
                                    .child(div().flex().gap(px(8.)).children(
                                        currencies.iter().map(|cur| {
                                            let active = *cur == cur_currency;
                                            let cur_click = cur.clone();
                                            div()
                                                .id(SharedString::from(format!(
                                                    "change-pm-cur-{cur}"
                                                )))
                                                .px(px(12.))
                                                .py(px(6.))
                                                .rounded(px(6.))
                                                .bg(if active {
                                                    color("--control-primary-background-default")
                                                } else {
                                                    color("--control-secondary-background-default")
                                                })
                                                .cursor_pointer()
                                                .text_size(px(13.))
                                                .font_weight(FontWeight(600.))
                                                .text_color(if active {
                                                    color("--white")
                                                } else {
                                                    color("--text-strong")
                                                })
                                                .child(cur.clone())
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    if let Some(
                                                        NitroMgmtOverlay::ChangePaymentMethod {
                                                            selected_currency,
                                                            ..
                                                        },
                                                    ) = this.nitro_mgmt_overlay.as_mut()
                                                    {
                                                        *selected_currency = cur_click.clone();
                                                    }
                                                    cx.notify();
                                                }))
                                        }),
                                    )),
                            )
                        })
                        .into_any_element()
                };
                div()
                    .id("change-payment-method-modal")
                    .occlude()
                    .w(px(460.))
                    .p(px(20.))
                    .rounded(px(12.))
                    .bg(color("--modal-background"))
                    .border_1()
                    .border_color(color("--border-subtle"))
                    .flex()
                    .flex_col()
                    .gap(px(14.))
                    .on_click(cx.listener(|_, _, _, cx| cx.stop_propagation()))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(px(18.))
                                    .font_weight(FontWeight(700.))
                                    .text_color(color("--text-strong"))
                                    .child(dc_intl::t("SgX7Ra")),
                            )
                            .child(
                                div()
                                    .id("change-pm-close")
                                    .size(px(28.))
                                    .rounded(px(6.))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(color("--background-mod-subtle")))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(icon("modal_close", 16., "--icon-subtle"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.nitro_mgmt_overlay = None;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(body)
                    .into_any_element()
            }
            NitroMgmtOverlay::ConfirmPriceChange {
                subscription_id,
                payment_source_id,
                new_currency_and_price,
            } => {
                const LOCALIZED_PRICING_HELP: &str =
                    "https://support.discord.com/hc/en-us/articles/4407269525911";
                let sub_id = subscription_id.clone();
                let src_id = payment_source_id.clone();
                let body_text = format_plain(
                    "oZBduD",
                    &[
                        (
                            "newCurrencyAndPrice",
                            Arg::Str(Cow::Borrowed(new_currency_and_price)),
                        ),
                        (
                            "helpCenterLink",
                            Arg::Str(Cow::Borrowed(LOCALIZED_PRICING_HELP)),
                        ),
                    ],
                );
                div()
                    .id("confirm-price-change-modal")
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
                            .p(px(20.))
                            .flex()
                            .flex_col()
                            .gap(px(10.))
                            .child(
                                div()
                                    .text_size(px(18.))
                                    .font_weight(FontWeight(700.))
                                    .text_color(color("--text-strong"))
                                    .child(dc_intl::t("eZFTbu")),
                            )
                            .child(
                                div()
                                    .text_size(px(14.))
                                    .line_height(px(20.))
                                    .text_color(color("--text-default"))
                                    .child(body_text),
                            ),
                    )
                    .child(
                        div()
                            .px(px(20.))
                            .py(px(14.))
                            .bg(color("--modal-footer-background"))
                            .border_t_1()
                            .border_color(color("--border-subtle"))
                            .flex()
                            .justify_end()
                            .gap(px(8.))
                            .child(
                                div()
                                    .id("confirm-price-no")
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
                                    .child(dc_intl::t("gm1Vej"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.nitro_mgmt_overlay = None;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                div()
                                    .id("confirm-price-yes")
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
                                    .child(dc_intl::t("p89ACt"))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let _ = this.requests.send(crate::net::Request::Rest {
                                            key: Some(format!("billing:sub-patch:{sub_id}")),
                                            method: reqwest::Method::PATCH,
                                            route: format!(
                                                "/users/@me/billing/subscriptions/{sub_id}"
                                            ),
                                            body: Some(serde_json::json!({
                                                "payment_source_id": src_id,
                                            })),
                                        });
                                        this.nitro_mgmt_overlay = None;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .into_any_element()
            }
            NitroMgmtOverlay::LeaveSquad {
                subscription_id,
                step,
                removing,
            } => {
                let sub_id = subscription_id.clone();
                let step_num = *step;
                let is_removing = *removing;
                let squad_name = dc_intl::t("aFBQ3d");
                let title = if step_num <= 1 {
                    dc_intl::format(
                        "4e7WtF",
                        &[(
                            "premiumGroupProductName",
                            Arg::Str(Cow::Borrowed(squad_name)),
                        )],
                    )
                } else {
                    dc_intl::format(
                        "IrvJHs",
                        &[(
                            "premiumGroupProductName",
                            Arg::Str(Cow::Borrowed(squad_name)),
                        )],
                    )
                };
                let subtitle = if step_num <= 1 {
                    dc_intl::format("3kVEg0", &[("cooldownMonths", Arg::Num(12.0))])
                } else {
                    dc_intl::format(
                        "cQDYKU",
                        &[
                            (
                                "premiumGroupProductName",
                                Arg::Str(Cow::Borrowed(squad_name)),
                            ),
                            ("cooldownMonths", Arg::Num(12.0)),
                        ],
                    )
                };
                let perks = [
                    (
                        "nitroplan_special_nitro_badge_on_your_profile",
                        "Nitro Badge",
                    ),
                    ("nitroplan_custom_profiles_and_more", "Custom Profiles"),
                    ("nitroplan_custom_emoji_anywhere", "Custom Emoji & Stickers"),
                    ("boost_gem", "2 Server Boosts"),
                    ("golive_tab_screen", "HD Screen Share"),
                    ("nitroplan_1gb_uploads", "500MB File Uploads"),
                ];
                div()
                    .id("leave-squad-modal")
                    .w(px(480.))
                    .rounded(px(12.))
                    .border_1()
                    .border_color(color("--border-subtle"))
                    .bg(solid("--background-surface-high"))
                    .flex()
                    .flex_col()
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .px(px(24.))
                            .pt(px(20.))
                            .pb(px(12.))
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
                                    .gap(px(6.))
                                    .child(
                                        div()
                                            .text_size(px(20.))
                                            .line_height(px(26.))
                                            .font_weight(FontWeight(700.))
                                            .text_color(color("--text-strong"))
                                            .child(title),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(14.))
                                            .line_height(px(20.))
                                            .text_color(color("--text-muted"))
                                            .child(subtitle),
                                    ),
                            )
                            .child(
                                div()
                                    .id("leave-squad-close")
                                    .flex_none()
                                    .size(px(28.))
                                    .rounded(px(6.))
                                    .hover(|s| s.bg(color("--background-mod-subtle")))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.nitro_mgmt_overlay = None;
                                        cx.notify();
                                    }))
                                    .child(icon("close", 16., "--interactive-text-default")),
                            ),
                    )
                    .when(step_num <= 1, |col| {
                        col.child(
                            div()
                                .px(px(24.))
                                .pb(px(16.))
                                .flex()
                                .flex_wrap()
                                .gap(px(8.))
                                .children(perks.into_iter().map(|(ic, label)| {
                                    div()
                                        .w(px(210.))
                                        .p(px(10.))
                                        .rounded(px(8.))
                                        .border_1()
                                        .border_color(color("--border-subtle"))
                                        .bg(solid("--background-base-lower"))
                                        .flex()
                                        .items_center()
                                        .gap(px(8.))
                                        .child(icon(ic, 18., "--text-brand"))
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .text_size(px(13.))
                                                .line_height(px(18.))
                                                .font_weight(FontWeight(500.))
                                                .text_color(color("--text-strong"))
                                                .child(label),
                                        )
                                })),
                        )
                    })
                    .child(
                        div()
                            .px(px(24.))
                            .py(px(16.))
                            .border_t_1()
                            .border_color(color("--border-subtle"))
                            .bg(solid("--background-base-lower"))
                            .rounded_b(px(12.))
                            .flex()
                            .items_center()
                            .justify_end()
                            .gap(px(8.))
                            .child(
                                div()
                                    .id("leave-squad-keep")
                                    .h(px(38.))
                                    .px(px(16.))
                                    .rounded(px(8.))
                                    .border_1()
                                    .border_color(color("--border-subtle"))
                                    .bg(color("--control-secondary-background-default"))
                                    .hover(|s| s.bg(color("--control-secondary-background-hover")))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .text_size(px(14.))
                                    .font_weight(FontWeight(600.))
                                    .text_color(color("--text-strong"))
                                    .child(dc_intl::t("UFHNtO"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.nitro_mgmt_overlay = None;
                                        cx.notify();
                                    })),
                            )
                            .child(if step_num <= 1 {
                                div()
                                    .id("leave-squad-continue")
                                    .h(px(38.))
                                    .px(px(16.))
                                    .rounded(px(8.))
                                    .bg(color("--control-primary-background-default"))
                                    .hover(|s| s.bg(color("--control-primary-background-hover")))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .text_size(px(14.))
                                    .font_weight(FontWeight(600.))
                                    .text_color(color("--control-primary-text-default"))
                                    .child(dc_intl::t("3PatSz"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if let Some(NitroMgmtOverlay::LeaveSquad { step, .. }) =
                                            this.nitro_mgmt_overlay.as_mut()
                                        {
                                            *step = 2;
                                        }
                                        cx.notify();
                                    }))
                                    .into_any_element()
                            } else {
                                div()
                                    .id("leave-squad-confirm")
                                    .h(px(38.))
                                    .px(px(16.))
                                    .rounded(px(8.))
                                    .bg(color("--control-critical-primary-background-default"))
                                    .hover(|s| {
                                        s.bg(color("--control-critical-primary-background-hover"))
                                    })
                                    .when(is_removing, |d| d.opacity(0.65))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .text_size(px(14.))
                                    .font_weight(FontWeight(600.))
                                    .text_color(color("--white"))
                                    .child(dc_intl::t("cY+Oob"))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if is_removing {
                                            return;
                                        }
                                        let uid = this
                                            .stores
                                            .me()
                                            .map(|u| u.id.to_string())
                                            .unwrap_or_else(|| "@me".to_owned());
                                        let _ =
                                            this.requests.send(leave_squad_request(&sub_id, &uid));
                                        this.nitro_mgmt_overlay = None;
                                        cx.notify();
                                    }))
                                    .into_any_element()
                            }),
                    )
                    .into_any_element()
            }
            NitroMgmtOverlay::CancelSquadInvite {
                subscription_id,
                invited_user_id,
                invited_user_name,
                already_accepted,
                has_error,
                submitting,
            } => {
                let sub_id = subscription_id.clone();
                let user_id = invited_user_id.clone();
                let product = dc_intl::t("aFBQ3d");
                let title = if *already_accepted {
                    dc_intl::t("grjTat").to_owned()
                } else {
                    dc_intl::t("U439m2").to_owned()
                };
                let subtitle = if *already_accepted {
                    dc_intl::t("VgTgGu").to_owned()
                } else {
                    format_plain(
                        "Sv6+Ox",
                        &[
                            ("memberName", Arg::Str(Cow::Borrowed(invited_user_name))),
                            ("premiumGroupProductName", Arg::Str(Cow::Borrowed(product))),
                        ],
                    )
                };
                let is_submitting = *submitting;
                let is_already_accepted = *already_accepted;
                let show_err = *has_error && !is_already_accepted;
                div()
                    .id("nitro-cancel-squad-invite-modal")
                    .w(px(440.))
                    .max_w(px(440.))
                    .rounded(px(12.))
                    .bg(solid("--background-surface-high"))
                    .border_1()
                    .border_color(color("--border-subtle"))
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .px(px(20.))
                            .pt(px(20.))
                            .pb(px(12.))
                            .flex()
                            .items_start()
                            .justify_between()
                            .gap(px(12.))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .flex()
                                    .flex_col()
                                    .gap(px(8.))
                                    .child(
                                        div()
                                            .text_size(px(18.))
                                            .line_height(px(24.))
                                            .font_weight(FontWeight(700.))
                                            .text_color(color("--text-strong"))
                                            .child(title),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(14.))
                                            .line_height(px(20.))
                                            .text_color(color("--text-muted"))
                                            .child(subtitle),
                                    ),
                            )
                            .child(
                                div()
                                    .id("nitro-cancel-squad-invite-close")
                                    .size(px(28.))
                                    .rounded(px(6.))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(color("--background-mod-subtle")))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.nitro_mgmt_overlay = None;
                                        cx.notify();
                                    }))
                                    .child(icon("close", 16., "--icon-subtle")),
                            ),
                    )
                    .when(show_err, |col| {
                        col.child(
                            div()
                                .mx(px(20.))
                                .mb(px(12.))
                                .p(px(10.))
                                .rounded(px(8.))
                                .border_1()
                                .border_color(color("--status-danger"))
                                .bg(rgba(0xda373c1a))
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .child(icon("shop_circle_error", 18., "--status-danger"))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w(px(0.))
                                        .text_size(px(13.))
                                        .line_height(px(18.))
                                        .text_color(color("--text-default"))
                                        .child(dc_intl::t("rTU7/z")),
                                ),
                        )
                    })
                    .child(
                        div()
                            .px(px(20.))
                            .py(px(16.))
                            .bg(solid("--background-base-lower"))
                            .border_t_1()
                            .border_color(color("--border-subtle"))
                            .flex()
                            .items_center()
                            .justify_end()
                            .child(if is_already_accepted {
                                div()
                                    .id("nitro-cancel-squad-invite-manage")
                                    .px(px(16.))
                                    .py(px(8.))
                                    .rounded(px(8.))
                                    .bg(color("--control-secondary-background-default"))
                                    .hover(|s| s.bg(color("--control-secondary-background-hover")))
                                    .cursor_pointer()
                                    .text_size(px(14.))
                                    .font_weight(FontWeight(600.))
                                    .text_color(color("--control-secondary-text-default"))
                                    .child(dc_intl::t("+YO9kw"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.nitro_mgmt_overlay = None;
                                        this.open_settings_section("Subscriptions", cx);
                                        cx.notify();
                                    }))
                                    .into_any_element()
                            } else {
                                div()
                                    .id("nitro-cancel-squad-invite-submit")
                                    .px(px(16.))
                                    .py(px(8.))
                                    .rounded(px(8.))
                                    .bg(color("--status-danger"))
                                    .when(is_submitting, |d| d.opacity(0.6))
                                    .when(!is_submitting, |d| d.cursor_pointer())
                                    .text_size(px(14.))
                                    .font_weight(FontWeight(600.))
                                    .text_color(color("--white"))
                                    .child(dc_intl::t("2blqtw"))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if let Some(NitroMgmtOverlay::CancelSquadInvite {
                                            submitting,
                                            has_error,
                                            ..
                                        }) = this.nitro_mgmt_overlay.as_mut()
                                        {
                                            if *submitting {
                                                return;
                                            }
                                            *submitting = true;
                                            *has_error = false;
                                        }
                                        let _ = this
                                            .requests
                                            .send(cancel_squad_invite_request(&sub_id, &user_id));
                                        cx.notify();
                                    }))
                                    .into_any_element()
                            }),
                    )
                    .into_any_element()
            }
            NitroMgmtOverlay::InviteSquadMembers {
                subscription_id,
                step,
                available_seats,
                search_query,
                candidates,
                selected_ids,
                fetch_error,
                submitting,
                results,
            } => {
                let sub_id = subscription_id.clone();
                let product = dc_intl::t("aFBQ3d");
                if *step == 2 {
                    let sent_count = results.iter().filter(|r| r.is_success).count();
                    let title = dc_intl::format(
                        "MIiPur",
                        &[
                            ("premiumGroupProductName", Arg::Str(Cow::Borrowed(product))),
                            ("sentCount", Arg::Num(sent_count as f64)),
                        ],
                    );
                    let subtitle = format_plain("olkQkj", &[]);
                    div()
                        .id("nitro-invite-squad-step2")
                        .w(px(460.))
                        .rounded(px(12.))
                        .bg(solid("--background-surface-high"))
                        .border_1()
                        .border_color(color("--border-subtle"))
                        .overflow_hidden()
                        .flex()
                        .flex_col()
                        .on_click(|_, _, cx| cx.stop_propagation())
                        .child(
                            div()
                                .p(px(20.))
                                .bg(linear_gradient(
                                    135.,
                                    linear_color_stop(rgba(0x8547c644), 0.),
                                    linear_color_stop(rgba(0xeb459e44), 1.),
                                ))
                                .border_b_1()
                                .border_color(color("--border-subtle"))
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
                                        .gap(px(6.))
                                        .child(
                                            div()
                                                .size(px(44.))
                                                .rounded(px(10.))
                                                .bg(linear_gradient(
                                                    135.,
                                                    linear_color_stop(rgba(0x8547c6ff), 0.),
                                                    linear_color_stop(rgba(0xeb459eff), 1.),
                                                ))
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .child(icon("nitro_wheel", 24., "--white")),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(18.))
                                                .font_weight(FontWeight(700.))
                                                .text_color(color("--text-strong"))
                                                .child(title),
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
                                        .id("nitro-invite-squad-s2-close")
                                        .size(px(28.))
                                        .rounded(px(6.))
                                        .cursor_pointer()
                                        .hover(|s| s.bg(color("--background-mod-subtle")))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .child(icon(
                                            "modal_close",
                                            16.,
                                            "--interactive-icon-default",
                                        ))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.nitro_mgmt_overlay = None;
                                            cx.notify();
                                        })),
                                ),
                        )
                        .child(div().p(px(16.)).flex().flex_col().gap(px(8.)).children(
                            results.iter().enumerate().map(|(i, rec)| {
                                let is_err = !rec.is_success;
                                let fail_msg = dc_intl::format(
                                    "Y/oMwY",
                                    &[("userName", Arg::Str(Cow::Borrowed(&rec.name)))],
                                );
                                let initial = rec
                                    .name
                                    .chars()
                                    .next()
                                    .unwrap_or('?')
                                    .to_uppercase()
                                    .to_string();
                                div()
                                    .id(SharedString::from(format!("squad-res-{i}")))
                                    .p(px(10.))
                                    .rounded(px(8.))
                                    .border_1()
                                    .border_color(if is_err {
                                        color("--status-danger")
                                    } else {
                                        color("--border-subtle")
                                    })
                                    .bg(if is_err {
                                        rgba(0xda373c1a)
                                    } else {
                                        solid("--background-base-lower")
                                    })
                                    .flex()
                                    .items_center()
                                    .gap(px(10.))
                                    .child(
                                        div()
                                            .size(px(32.))
                                            .rounded_full()
                                            .bg(color("--brand-500"))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .text_size(px(13.))
                                            .font_weight(FontWeight(700.))
                                            .text_color(color("--white"))
                                            .child(initial),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .flex()
                                            .flex_col()
                                            .gap(px(2.))
                                            .child(
                                                div()
                                                    .text_size(px(14.))
                                                    .font_weight(FontWeight(600.))
                                                    .text_color(color("--text-strong"))
                                                    .child(rec.name.clone()),
                                            )
                                            .when(is_err, |col| {
                                                col.child(
                                                    div()
                                                        .text_size(px(12.))
                                                        .line_height(px(16.))
                                                        .text_color(color("--text-default"))
                                                        .child(fail_msg),
                                                )
                                            }),
                                    )
                                    .when(rec.is_success, |row| {
                                        row.child(
                                            div()
                                                .id(SharedString::from(format!(
                                                    "squad-res-msg-{i}"
                                                )))
                                                .h(px(30.))
                                                .px(px(12.))
                                                .rounded(px(6.))
                                                .bg(color("--control-secondary-background-default"))
                                                .cursor_pointer()
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .text_size(px(12.))
                                                .font_weight(FontWeight(600.))
                                                .text_color(color(
                                                    "--control-secondary-text-default",
                                                ))
                                                .child(dc_intl::t("g33r/P"))
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.nitro_mgmt_overlay = None;
                                                    cx.notify();
                                                })),
                                        )
                                    })
                            }),
                        ))
                        .into_any_element()
                } else if *fetch_error {
                    div()
                        .id("nitro-invite-squad-error")
                        .w(px(400.))
                        .p(px(20.))
                        .rounded(px(12.))
                        .bg(solid("--background-surface-high"))
                        .border_1()
                        .border_color(color("--border-subtle"))
                        .flex()
                        .flex_col()
                        .gap(px(10.))
                        .on_click(|_, _, cx| cx.stop_propagation())
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(
                                    div()
                                        .text_size(px(18.))
                                        .font_weight(FontWeight(700.))
                                        .text_color(color("--text-strong"))
                                        .child(dc_intl::t("54lM5y")),
                                )
                                .child(
                                    div()
                                        .id("nitro-invite-squad-err-x")
                                        .size(px(28.))
                                        .rounded(px(6.))
                                        .cursor_pointer()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .child(icon(
                                            "modal_close",
                                            16.,
                                            "--interactive-icon-default",
                                        ))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.nitro_mgmt_overlay = None;
                                            cx.notify();
                                        })),
                                ),
                        )
                        .child(
                            div()
                                .text_size(px(14.))
                                .line_height(px(20.))
                                .text_color(color("--text-muted"))
                                .child(dc_intl::t("zrtwpV")),
                        )
                        .into_any_element()
                } else if candidates.is_empty() && search_query.is_empty() {
                    div()
                        .id("nitro-invite-squad-empty")
                        .w(px(400.))
                        .p(px(20.))
                        .rounded(px(12.))
                        .bg(solid("--background-surface-high"))
                        .border_1()
                        .border_color(color("--border-subtle"))
                        .flex()
                        .flex_col()
                        .gap(px(10.))
                        .on_click(|_, _, cx| cx.stop_propagation())
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(
                                    div()
                                        .text_size(px(18.))
                                        .font_weight(FontWeight(700.))
                                        .text_color(color("--text-strong"))
                                        .child(dc_intl::t("ONaJLH")),
                                )
                                .child(
                                    div()
                                        .id("nitro-invite-squad-empty-x")
                                        .size(px(28.))
                                        .rounded(px(6.))
                                        .cursor_pointer()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .child(icon(
                                            "modal_close",
                                            16.,
                                            "--interactive-icon-default",
                                        ))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.nitro_mgmt_overlay = None;
                                            cx.notify();
                                        })),
                                ),
                        )
                        .child(
                            div()
                                .text_size(px(14.))
                                .line_height(px(20.))
                                .text_color(color("--text-muted"))
                                .child(format_plain("0LHbPc", &[])),
                        )
                        .into_any_element()
                } else {
                    let subtitle = format_plain(
                        "qSWXaf",
                        &[
                            ("totalSeats", Arg::Num(5.)),
                            ("premiumGroupProductName", Arg::Str(Cow::Borrowed(product))),
                        ],
                    );
                    let seats = *available_seats;
                    let can_send = !selected_ids.is_empty() && !*submitting;
                    let selected_tags: Vec<(String, String)> = selected_ids
                        .iter()
                        .filter_map(|uid| {
                            candidates
                                .iter()
                                .find(|c| &c.user_id == uid)
                                .map(|c| (c.user_id.clone(), c.name.clone()))
                        })
                        .collect();
                    let send_ids = selected_ids.clone();
                    let send_candidates = candidates.clone();

                    div()
                        .id("nitro-invite-squad-step1")
                        .w(px(460.))
                        .rounded(px(12.))
                        .bg(solid("--background-surface-high"))
                        .border_1()
                        .border_color(color("--border-subtle"))
                        .overflow_hidden()
                        .flex()
                        .flex_col()
                        .on_click(|_, _, cx| cx.stop_propagation())
                        .child(
                            div()
                                .px(px(20.))
                                .pt(px(20.))
                                .pb(px(12.))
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
                                                .text_size(px(18.))
                                                .font_weight(FontWeight(700.))
                                                .text_color(color("--text-strong"))
                                                .child(dc_intl::t("Um/7BM")),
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
                                        .id("nitro-invite-squad-s1-x")
                                        .size(px(28.))
                                        .rounded(px(6.))
                                        .cursor_pointer()
                                        .hover(|s| s.bg(color("--background-mod-subtle")))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .child(icon(
                                            "modal_close",
                                            16.,
                                            "--interactive-icon-default",
                                        ))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.nitro_mgmt_overlay = None;
                                            cx.notify();
                                        })),
                                ),
                        )
                        // Tag & search input row (`wRS8vo`)
                        .child(
                            div()
                                .mx(px(20.))
                                .mb(px(12.))
                                .min_h(px(40.))
                                .px(px(10.))
                                .py(px(6.))
                                .rounded(px(8.))
                                .border_1()
                                .border_color(color("--input-border-default"))
                                .bg(color("--input-background-default"))
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap(px(6.))
                                .children(selected_tags.into_iter().enumerate().map(
                                    |(i, (uid, uname))| {
                                        div()
                                            .id(SharedString::from(format!("squad-tag-{i}")))
                                            .px(px(8.))
                                            .py(px(3.))
                                            .rounded(px(6.))
                                            .bg(color("--background-mod-strong"))
                                            .cursor_pointer()
                                            .flex()
                                            .items_center()
                                            .gap(px(4.))
                                            .text_size(px(12.))
                                            .font_weight(FontWeight(600.))
                                            .text_color(color("--text-strong"))
                                            .child(uname)
                                            .child(icon(
                                                "modal_close",
                                                12.,
                                                "--interactive-icon-default",
                                            ))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                if let Some(
                                                    NitroMgmtOverlay::InviteSquadMembers {
                                                        selected_ids,
                                                        ..
                                                    },
                                                ) = this.nitro_mgmt_overlay.as_mut()
                                                {
                                                    selected_ids.retain(|id| id != &uid);
                                                }
                                                cx.notify();
                                            }))
                                    },
                                ))
                                .when(selected_ids.is_empty(), |row| {
                                    row.child(
                                        div()
                                            .text_size(px(13.))
                                            .text_color(color("--text-muted"))
                                            .child(dc_intl::t("wRS8vo")),
                                    )
                                }),
                        )
                        // 288px scrollable eligible + ineligible candidate list
                        .child(
                            div()
                                .mx(px(20.))
                                .h(px(288.))
                                .overflow_hidden()
                                .flex()
                                .flex_col()
                                .gap(px(6.))
                                .when(candidates.is_empty(), |col| {
                                    col.items_center()
                                        .justify_center()
                                        .child(
                                            div()
                                                .text_size(px(15.))
                                                .font_weight(FontWeight(600.))
                                                .text_color(color("--text-strong"))
                                                .child(dc_intl::t("gaamNe")),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(13.))
                                                .text_color(color("--text-muted"))
                                                .child(dc_intl::t("nQcM39")),
                                        )
                                })
                                .children(candidates.iter().enumerate().map(|(idx, cand)| {
                                    let is_selected = selected_ids.contains(&cand.user_id);
                                    let at_cap = selected_ids.len() >= seats && !is_selected;
                                    let disabled = !cand.eligible || at_cap;
                                    let uid = cand.user_id.clone();
                                    let initial = cand
                                        .name
                                        .chars()
                                        .next()
                                        .unwrap_or('?')
                                        .to_uppercase()
                                        .to_string();
                                    let reason = (!cand.eligible).then(|| {
                                        dc_intl::format(
                                            "5tzM9V",
                                            &[
                                                (
                                                    "disabledUserName",
                                                    Arg::Str(Cow::Borrowed(&cand.name)),
                                                ),
                                                (
                                                    "premiumGroupProductName",
                                                    Arg::Str(Cow::Borrowed(product)),
                                                ),
                                            ],
                                        )
                                    });
                                    div()
                                        .id(SharedString::from(format!("squad-cand-{idx}")))
                                        .px(px(10.))
                                        .py(px(8.))
                                        .rounded(px(8.))
                                        .bg(solid(if is_selected {
                                            "--background-mod-strong"
                                        } else {
                                            "--background-base-lower"
                                        }))
                                        .when(disabled, |d| d.opacity(0.55))
                                        .when(!disabled, |d| {
                                            d.cursor_pointer()
                                                .hover(|s| s.bg(color("--background-mod-subtle")))
                                        })
                                        .flex()
                                        .items_center()
                                        .gap(px(10.))
                                        .child(
                                            div()
                                                .size(px(32.))
                                                .rounded_full()
                                                .bg(color("--brand-500"))
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .text_size(px(13.))
                                                .font_weight(FontWeight(700.))
                                                .text_color(color("--white"))
                                                .child(initial),
                                        )
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .flex()
                                                .flex_col()
                                                .child(
                                                    div()
                                                        .text_size(px(14.))
                                                        .font_weight(FontWeight(600.))
                                                        .text_color(color("--text-strong"))
                                                        .child(cand.name.clone()),
                                                )
                                                .child(
                                                    div()
                                                        .text_size(px(12.))
                                                        .text_color(color("--text-muted"))
                                                        .child(reason.unwrap_or_else(|| {
                                                            cand.username.clone()
                                                        })),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .size(px(20.))
                                                .rounded(px(5.))
                                                .border_1()
                                                .border_color(color(if is_selected {
                                                    "--control-primary-background-default"
                                                } else {
                                                    "--border-strong"
                                                }))
                                                .when(is_selected, |b| {
                                                    b.bg(color(
                                                        "--control-primary-background-default",
                                                    ))
                                                })
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .when(is_selected, |b| {
                                                    b.child(icon("ob_check", 12., "--white"))
                                                }),
                                        )
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if disabled {
                                                return;
                                            }
                                            if let Some(NitroMgmtOverlay::InviteSquadMembers {
                                                selected_ids,
                                                available_seats,
                                                ..
                                            }) = this.nitro_mgmt_overlay.as_mut()
                                            {
                                                if let Some(pos) =
                                                    selected_ids.iter().position(|id| id == &uid)
                                                {
                                                    selected_ids.remove(pos);
                                                } else if selected_ids.len() < *available_seats {
                                                    selected_ids.push(uid.clone());
                                                }
                                            }
                                            cx.notify();
                                        }))
                                })),
                        )
                        // Action bar: full-width Send Invite (`5fZHp3`)
                        .child(
                            div()
                                .p(px(20.))
                                .border_t_1()
                                .border_color(color("--border-subtle"))
                                .bg(solid("--background-base-lower"))
                                .child(
                                    div()
                                        .id("nitro-invite-squad-send")
                                        .w_full()
                                        .h(px(38.))
                                        .rounded(px(8.))
                                        .bg(color("--control-primary-background-default"))
                                        .when(!can_send, |d| d.opacity(0.5))
                                        .when(can_send, |d| d.cursor_pointer())
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_size(px(14.))
                                        .font_weight(FontWeight(600.))
                                        .text_color(color("--white"))
                                        .child(dc_intl::t("5fZHp3"))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if !can_send {
                                                return;
                                            }
                                            let _ = this.requests.send(squad_send_invites_request(
                                                &sub_id, &send_ids,
                                            ));
                                            let outcomes: Vec<SquadInviteOutcome> = send_ids
                                                .iter()
                                                .map(|uid| {
                                                    let name = send_candidates
                                                        .iter()
                                                        .find(|c| &c.user_id == uid)
                                                        .map_or_else(
                                                            || uid.clone(),
                                                            |c| c.name.clone(),
                                                        );
                                                    SquadInviteOutcome {
                                                        user_id: uid.clone(),
                                                        name,
                                                        is_success: true,
                                                    }
                                                })
                                                .collect();
                                            if let Some(NitroMgmtOverlay::InviteSquadMembers {
                                                step,
                                                results,
                                                submitting,
                                                ..
                                            }) = this.nitro_mgmt_overlay.as_mut()
                                            {
                                                *step = 2;
                                                *submitting = false;
                                                *results = outcomes;
                                            }
                                            cx.notify();
                                        })),
                                ),
                        )
                        .into_any_element()
                }
            }
        };

        Some(
            gpui::deferred(
                div()
                    .id("nitro-mgmt-backdrop")
                    .occlude()
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .bg(rgba(0x000000b3))
                    .flex()
                    .items_center()
                    .justify_center()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.nitro_mgmt_overlay = None;
                        cx.notify();
                    }))
                    .child(card),
            )
            .with_priority(6)
            .into_any_element(),
        )
    }

    /// Handles `DELETE /users/@me/billing/subscriptions/{sub}/members/{user}/invite` (module 115225):
    /// closes modal on success, transitions to "Invite already accepted" on error `100125`, else shows alert.
    pub(in crate::ui) fn handle_squad_invite_cancel_fetched(
        &mut self,
        key: &str,
        body: &Value,
        cx: &mut Context<Self>,
    ) -> bool {
        if !key.starts_with("billing:squad-cancel-invite:") {
            return false;
        }
        if let Some(NitroMgmtOverlay::CancelSquadInvite {
            already_accepted,
            has_error,
            submitting,
            ..
        }) = self.nitro_mgmt_overlay.as_mut()
        {
            *submitting = false;
            let (ok, inner) = super::super::unwrap_rest_response(body);
            match (ok, inner["code"].as_u64()) {
                (true, _) => {
                    self.nitro_mgmt_overlay = None;
                }
                (false, Some(code)) if code == SQUAD_INVITE_ALREADY_ACCEPTED_CODE => {
                    *already_accepted = true;
                    *has_error = false;
                }
                _ => {
                    *has_error = true;
                }
            }
            cx.notify();
        }
        true
    }

    /// Capture-only helper: `nitro-mgmt <alerts|squad-primary|squad-member|discount|preview-cancel|plan-change|close>`.
    #[cfg(feature = "capture")]
    pub(crate) fn script_nitro_mgmt(&mut self, mode: &str, cx: &mut Context<Self>) -> String {
        match mode.trim() {
            "alerts" => {
                self.nitro_mgmt_overlay = Some(NitroMgmtOverlay::Showcase {
                    title: dc_intl::t("/gs+Pz").to_owned(),
                    mode: ShowcaseMode::AlertsAndPayment,
                });
                cx.notify();
                "nitro-mgmt: alerts".into()
            }
            "squad-primary" => {
                self.nitro_mgmt_overlay = Some(NitroMgmtOverlay::Showcase {
                    title: dc_intl::t("/gs+Pz").to_owned(),
                    mode: ShowcaseMode::SquadPrimary,
                });
                cx.notify();
                "nitro-mgmt: squad-primary".into()
            }
            "squad-member" => {
                self.nitro_mgmt_overlay = Some(NitroMgmtOverlay::Showcase {
                    title: dc_intl::t("/gs+Pz").to_owned(),
                    mode: ShowcaseMode::SquadMember,
                });
                cx.notify();
                "nitro-mgmt: squad-member".into()
            }
            "discount" => {
                self.nitro_mgmt_overlay = Some(NitroMgmtOverlay::Showcase {
                    title: dc_intl::t("/gs+Pz").to_owned(),
                    mode: ShowcaseMode::DiscountBanner,
                });
                cx.notify();
                "nitro-mgmt: discount".into()
            }
            "preview-cancel" => {
                self.nitro_mgmt_overlay = Some(NitroMgmtOverlay::CancelPreview {
                    subscription_id: "100".into(),
                    plan_name: "Nitro".into(),
                    plan_price: "$9.99/month".into(),
                    tier: PremiumType::Nitro,
                    renewal_date: "December 20, 2026".into(),
                    renewal_rate: Some("$9.98/month".into()),
                    boost_count: 2,
                    boost_price: "$9.98".into(),
                    yearly: false,
                    kept_items: Vec::new(),
                    details_expanded: true,
                    busy: false,
                    failed: false,
                });
                cx.notify();
                "nitro-mgmt: preview-cancel".into()
            }
            "plan-change" => {
                self.nitro_mgmt_overlay = Some(NitroMgmtOverlay::CancelPlanChange {
                    subscription_id: "100".into(),
                    current_plan_name: "Nitro".into(),
                    pending_plan_name: "Nitro Basic".into(),
                    effective_date: "$9.99/month".into(),
                });
                cx.notify();
                "nitro-mgmt: plan-change".into()
            }
            "change-payment" => {
                self.nitro_mgmt_overlay = Some(NitroMgmtOverlay::ChangePaymentMethod {
                    subscription_id: "100".into(),
                    sources: vec![
                        ("ps_1".into(), "Visa ending in 4242".into()),
                        ("ps_2".into(), "PayPal (demo@example.com)".into()),
                    ],
                    selected_source: Some("ps_1".into()),
                    currencies: vec!["USD".into(), "EUR".into(), "TRY".into()],
                    selected_currency: "USD".into(),
                    external_url: None,
                    fetch_error: false,
                });
                cx.notify();
                "nitro-mgmt: change-payment".into()
            }
            "change-payment-error" => {
                self.nitro_mgmt_overlay = Some(NitroMgmtOverlay::ChangePaymentMethod {
                    subscription_id: "100".into(),
                    sources: Vec::new(),
                    selected_source: None,
                    currencies: Vec::new(),
                    selected_currency: "USD".into(),
                    external_url: None,
                    fetch_error: true,
                });
                cx.notify();
                "nitro-mgmt: change-payment-error".into()
            }
            "confirm-price-change" => {
                self.nitro_mgmt_overlay = Some(NitroMgmtOverlay::ConfirmPriceChange {
                    subscription_id: "100".into(),
                    payment_source_id: "ps_2".into(),
                    new_currency_and_price: "€9.99 / Month".into(),
                });
                cx.notify();
                "nitro-mgmt: confirm-price-change".into()
            }
            "discount-confirm" => {
                self.nitro_mgmt_overlay = Some(NitroMgmtOverlay::ClaimDiscount {
                    percent: 30,
                    offer_id: "offer_demo_30".into(),
                    applied: false,
                    busy: false,
                    error: None,
                });
                cx.notify();
                "nitro-mgmt: discount-confirm".into()
            }
            "discount-applied" => {
                self.nitro_mgmt_overlay = Some(NitroMgmtOverlay::ClaimDiscount {
                    percent: 30,
                    offer_id: "offer_demo_30".into(),
                    applied: true,
                    busy: false,
                    error: None,
                });
                cx.notify();
                "nitro-mgmt: discount-applied".into()
            }
            "leave-squad-1" => {
                self.nitro_mgmt_overlay = Some(NitroMgmtOverlay::LeaveSquad {
                    subscription_id: "sub_squad_1".into(),
                    step: 1,
                    removing: false,
                });
                cx.notify();
                "nitro-mgmt: leave-squad-1".into()
            }
            "leave-squad-2" => {
                self.nitro_mgmt_overlay = Some(NitroMgmtOverlay::LeaveSquad {
                    subscription_id: "sub_squad_1".into(),
                    step: 2,
                    removing: false,
                });
                cx.notify();
                "nitro-mgmt: leave-squad-2".into()
            }
            "cancel-invite" => {
                self.nitro_mgmt_overlay = Some(NitroMgmtOverlay::CancelSquadInvite {
                    subscription_id: "sub_squad_1".into(),
                    invited_user_id: "987654321".into(),
                    invited_user_name: "Alex".into(),
                    already_accepted: false,
                    has_error: false,
                    submitting: false,
                });
                cx.notify();
                "nitro-mgmt: cancel-invite".into()
            }
            "cancel-invite-accepted" => {
                self.nitro_mgmt_overlay = Some(NitroMgmtOverlay::CancelSquadInvite {
                    subscription_id: "sub_squad_1".into(),
                    invited_user_id: "987654321".into(),
                    invited_user_name: "Alex".into(),
                    already_accepted: true,
                    has_error: false,
                    submitting: false,
                });
                cx.notify();
                "nitro-mgmt: cancel-invite-accepted".into()
            }
            "invite-squad-1" => {
                self.nitro_mgmt_overlay = Some(NitroMgmtOverlay::InviteSquadMembers {
                    subscription_id: "sub_squad_1".into(),
                    step: 1,
                    available_seats: 3,
                    search_query: String::new(),
                    candidates: vec![
                        SquadInviteCandidate {
                            user_id: "u1".into(),
                            name: "Mina".into(),
                            username: "@mina".into(),
                            eligible: true,
                        },
                        SquadInviteCandidate {
                            user_id: "u2".into(),
                            name: "Kaan".into(),
                            username: "@kaan".into(),
                            eligible: true,
                        },
                        SquadInviteCandidate {
                            user_id: "u3".into(),
                            name: "Devon".into(),
                            username: "@devon".into(),
                            eligible: false,
                        },
                    ],
                    selected_ids: vec!["u1".into()],
                    fetch_error: false,
                    submitting: false,
                    results: Vec::new(),
                });
                cx.notify();
                "nitro-mgmt: invite-squad-1".into()
            }
            "invite-squad-2" => {
                self.nitro_mgmt_overlay = Some(NitroMgmtOverlay::InviteSquadMembers {
                    subscription_id: "sub_squad_1".into(),
                    step: 2,
                    available_seats: 3,
                    search_query: String::new(),
                    candidates: Vec::new(),
                    selected_ids: Vec::new(),
                    fetch_error: false,
                    submitting: false,
                    results: vec![
                        SquadInviteOutcome {
                            user_id: "u1".into(),
                            name: "Mina".into(),
                            is_success: true,
                        },
                        SquadInviteOutcome {
                            user_id: "u3".into(),
                            name: "Devon".into(),
                            is_success: false,
                        },
                    ],
                });
                cx.notify();
                "nitro-mgmt: invite-squad-2".into()
            }
            "invite-squad-empty" => {
                self.nitro_mgmt_overlay = Some(NitroMgmtOverlay::InviteSquadMembers {
                    subscription_id: "sub_squad_1".into(),
                    step: 1,
                    available_seats: 3,
                    search_query: String::new(),
                    candidates: Vec::new(),
                    selected_ids: Vec::new(),
                    fetch_error: false,
                    submitting: false,
                    results: Vec::new(),
                });
                cx.notify();
                "nitro-mgmt: invite-squad-empty".into()
            }
            "invite-squad-error" => {
                self.nitro_mgmt_overlay = Some(NitroMgmtOverlay::InviteSquadMembers {
                    subscription_id: "sub_squad_1".into(),
                    step: 1,
                    available_seats: 3,
                    search_query: String::new(),
                    candidates: Vec::new(),
                    selected_ids: Vec::new(),
                    fetch_error: true,
                    submitting: false,
                    results: Vec::new(),
                });
                cx.notify();
                "nitro-mgmt: invite-squad-error".into()
            }
            "close" => {
                self.nitro_mgmt_overlay = None;
                cx.notify();
                "nitro-mgmt: closed".into()
            }
            other => format!("nitro-mgmt: unknown mode {other}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extended_cancel_subtitle_covers_group_plan_and_blocked_payments() {
        let (gt, gb) = extended_cancel_subtitle(
            status::ACTIVE,
            PremiumType::Nitro,
            "Dec 20, 2026",
            true,
            false,
        );
        assert_eq!(gt, "Cancel subscription");
        assert!(gb.contains("Nitro Squad"));

        let (_, ru) = extended_cancel_subtitle(
            status::ACTIVE,
            PremiumType::Nitro,
            "Dec 20, 2026",
            false,
            true,
        );
        assert!(ru.contains("Russia"));

        let (_, imm) = extended_cancel_subtitle(
            status::PAST_DUE,
            PremiumType::Nitro,
            "Dec 20, 2026",
            false,
            false,
        );
        assert!(imm.contains("immediately"));
    }

    #[test]
    fn status_action_labels_cover_all_488110_states() {
        assert_eq!(
            status_action_labels(status::ACTIVE, true),
            vec!["Manage Subscription"]
        );
        assert_eq!(
            status_action_labels(status::CANCELED, false),
            vec!["Re-subscribe"]
        );
        assert_eq!(
            status_action_labels(PAUSED, false),
            vec!["Cancel or Pause Subscription", "Resume Subscription"]
        );
        assert_eq!(
            status_action_labels(PAUSE_PENDING, false),
            vec!["Cancel Subscription", "Cancel Pause"]
        );
        assert_eq!(
            status_action_labels(status::PAST_DUE, false),
            vec!["Cancel", "Restore Subscription"]
        );
    }

    #[test]
    fn leave_squad_205463_route_and_keys() {
        let Request::Rest { method, route, .. } = leave_squad_request("sub-99", "user-42") else {
            panic!("expected Rest");
        };
        assert_eq!(method, reqwest::Method::DELETE);
        assert_eq!(
            route,
            "/users/@me/billing/subscriptions/sub-99/members/user-42"
        );
        for k in [
            "aFBQ3d", "4e7WtF", "3kVEg0", "UFHNtO", "IrvJHs", "cQDYKU", "3PatSz", "cY+Oob",
        ] {
            assert!(dc_intl::has_key(k), "missing 205463 key {k}");
        }
    }

    #[test]
    fn cancel_squad_invite_115225_route_and_keys() {
        let Request::Rest { method, route, .. } = cancel_squad_invite_request("sub-99", "user-42")
        else {
            panic!("expected Rest");
        };
        assert_eq!(method, reqwest::Method::DELETE);
        assert_eq!(
            route,
            "/users/@me/billing/subscriptions/sub-99/members/user-42/invite"
        );
        assert_eq!(SQUAD_INVITE_ALREADY_ACCEPTED_CODE, 100_125);
        for k in [
            "U439m2", "Sv6+Ox", "2blqtw", "grjTat", "VgTgGu", "+YO9kw", "rTU7/z", "aFBQ3d",
        ] {
            assert!(dc_intl::has_key(k), "missing 115225 key {k}");
        }
    }

    #[test]
    fn invite_squad_members_307399_routes_and_intl() {
        for k in [
            "Um/7BM", "qSWXaf", "wRS8vo", "5fZHp3", "gaamNe", "nQcM39", "5tzM9V", "54lM5y",
            "zrtwpV", "ONaJLH", "0LHbPc", "MIiPur", "olkQkj", "Y/oMwY", "g33r/P", "aFBQ3d",
        ] {
            assert!(dc_intl::has_key(k), "missing 307399 key {k}");
        }
        assert!(matches!(
            squad_eligible_users_request("sub-99", 0, "alex"),
            Request::Rest { method, route, .. }
                if method == reqwest::Method::GET
                    && route == "/users/@me/billing/subscriptions/sub-99/eligible-users?index=0&query=alex"
        ));
        assert!(matches!(
            squad_send_invites_request("sub-99", &["1".to_owned(), "2".to_owned()]),
            Request::Rest { method, route, body: Some(ref b), .. }
                if method == reqwest::Method::POST
                    && route == "/users/@me/billing/subscriptions/sub-99/invites"
                    && b["user_ids"][0] == "1"
        ));
    }
}
