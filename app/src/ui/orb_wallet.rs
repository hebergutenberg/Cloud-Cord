//! Orb Wallet Popout & Active Challenges Panel (module 150849, secondary bundle 312653).
//!
//! Opened from the Orbs balance pill on Quest Home (`quests.rs`) and Shop (`shop.rs`).
//! Fetches:
//! - `GET /users/@me/virtual-currency/total-redeemed`
//! - `GET /users/@me/achievements/list?reward_type=orbs`
//! - `POST /users/@me/achievements/{id}/claim`
//! - `POST /users/@me/achievements/unread-ack`
//!
//! Renders the 340px wallet card (`XKj5L9`), balance header (`cKwv4k`/`zPaLL9`), next Nitro Orbs
//! tag (`04j3XV`), primary CTA card (Shop Orbs `v8QrJf`/`HACucK`/`7raRgL` or Nitro Upsell
//! `ZqCAos`/`Ba/7wO`/`U9UQJE`/`FkfrRH`), Active Challenges (`H6Ny8N`, multiplier pills
//! `OHLdjq`/`WOMrJf`, rows with `B8Fxns`/`h2qWpS`/`WmfVjs`/`k6h2J3`, cleared state `xOP5OP`/
//! `XW2CuY`, error retry `ggLzeg`, claim error `FYb5rH`), unclaimed account notice
//! (`qxk9zo`/`gP/vPe`), and footer (`JALI2K`, `pWG4ze`, `B5tZXw`, `5qZv9E`).

use super::{Root, color, icon};
use crate::net::Request;
use dc_intl::Arg;
use dc_state::premium::PremiumType;
use gpui::{
    AnyElement, Context, FontWeight, IntoElement, ScrollHandle, deferred, div, linear_color_stop,
    linear_gradient, prelude::*, px, rgba,
};
use serde_json::{Value, json};
use std::collections::HashSet;

pub(crate) const BALANCE_KEY: &str = "orbs:balance";
pub(crate) const PROGRAM_REWARDS_KEY: &str = "orbs:program-rewards";
pub(crate) const TOTAL_REDEEMED_KEY: &str = "orbs:total-redeemed";
pub(crate) const ACHIEVEMENTS_LIST_KEY: &str = "orbs:achievements-list";
pub(crate) const ACHIEVEMENTS_CLAIM_PREFIX: &str = "orbs:achievement-claim:";
pub(crate) const ACHIEVEMENTS_UNREAD_ACK_KEY: &str = "orbs:achievements-unread-ack";
/// Module 787844 (`POST /virtual-currency/skus/{skuId}/redeem`).
pub(crate) const REDEEM_SKU_PREFIX: &str = "orbs:redeem-sku:";

const ORBS_HELP_URL: &str = "https://support.discord.com/hc/en-us/articles/30593690165783";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ChallengeStatus {
    InProgress,
    Claimable,
    Claimed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct OrbChallenge {
    pub id: String,
    pub title: String,
    pub orb_amount: u64,
    pub status: ChallengeStatus,
}

#[derive(Clone, Debug)]
pub(crate) struct OrbWalletState {
    pub open: bool,
    pub loading: bool,
    pub load_error: bool,
    pub claim_error: bool,
    pub balance: Option<u64>,
    pub total_redeemed: u64,
    pub next_nitro_orbs_days: Option<(u64, u32)>,
    pub orb_multiplier: f32,
    pub primary_card_dismissed: bool,
    pub unclaimed_account: bool,
    pub challenges: Vec<OrbChallenge>,
    pub claiming_ids: HashSet<String>,
    pub challenges_scroll: ScrollHandle,
    /// Module 717983 `"{orbAmount} Orbs, delivered"` modal: `Some((orb_amount, is_gifting))`.
    pub delivered_modal: Option<(u64, bool)>,
}

impl Default for OrbWalletState {
    fn default() -> Self {
        Self {
            open: false,
            loading: false,
            load_error: false,
            claim_error: false,
            balance: None,
            total_redeemed: 0,
            next_nitro_orbs_days: None,
            orb_multiplier: 1.0,
            primary_card_dismissed: false,
            unclaimed_account: false,
            challenges: Vec::new(),
            claiming_ids: HashSet::new(),
            challenges_scroll: ScrollHandle::new(),
            delivered_modal: None,
        }
    }
}

/// Maps an achievement payload entry from REST or Gateway to `ChallengeStatus` (`None` = Ineligible / hidden).
pub(crate) fn challenge_status_from_value(a: &Value) -> Option<ChallengeStatus> {
    if let Some(code) = a["status"].as_i64() {
        return match code {
            4 => None,
            3 => Some(ChallengeStatus::Claimed),
            2 => Some(ChallengeStatus::Claimable),
            _ => Some(ChallengeStatus::InProgress),
        };
    }
    if a["claimed"].as_bool().unwrap_or(false) {
        Some(ChallengeStatus::Claimed)
    } else if a["completed"].as_bool().unwrap_or(false) {
        Some(ChallengeStatus::Claimable)
    } else {
        Some(ChallengeStatus::InProgress)
    }
}

/// Parses `/users/@me/achievements/list?reward_type=orbs` supporting real `achievement_identifier` & integer `status`.
pub(crate) fn parse_orb_challenges(inner: &Value) -> Vec<OrbChallenge> {
    inner["achievements"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|a| {
            let id = a["achievement_identifier"]
                .as_str()
                .or_else(|| a["id"].as_str())
                .filter(|s| !s.is_empty())?
                .to_owned();
            let status = challenge_status_from_value(a)?;
            let title = a["title"]
                .as_str()
                .or_else(|| a["name"].as_str())
                .unwrap_or("Challenge")
                .to_owned();
            let orb_amount = a["reward_amount"]
                .as_u64()
                .or_else(|| a["orb_amount"].as_u64())
                .unwrap_or(100);
            Some(OrbChallenge {
                id,
                title,
                orb_amount,
                status,
            })
        })
        .collect()
}

/// Transitions wallet challenge & returns the authoritative new Orbs balance without double-counting claims.
pub(crate) fn apply_achievement_claim_result(
    wallet: &mut OrbWalletState,
    id: &str,
    ok: bool,
    server_balance: Option<u64>,
) -> Option<u64> {
    wallet.claiming_ids.remove(id);
    if !ok {
        wallet.claim_error = true;
        if let Some(ch) = wallet.challenges.iter_mut().find(|c| c.id == id) {
            ch.status = ChallengeStatus::Claimable;
        }
        return None;
    }
    wallet.claim_error = false;
    let mut newly_claimed_reward = 0u64;
    if let Some(ch) = wallet.challenges.iter_mut().find(|c| c.id == id) {
        if ch.status != ChallengeStatus::Claimed {
            newly_claimed_reward = ch.orb_amount;
        }
        ch.status = ChallengeStatus::Claimed;
    }
    server_balance.or_else(|| wallet.balance.map(|b| b + newly_claimed_reward))
}

/// `GET /users/@me/virtual-currency/balance`: `{ "balance": <orbs> }`.
pub(crate) fn balance_request() -> Request {
    Request::Rest {
        key: Some(BALANCE_KEY.to_owned()),
        method: reqwest::Method::GET,
        route: super::shop::data::BALANCE_ROUTE.to_owned(),
        body: None,
    }
}

/// `GET /users/@me/program-rewards`: multiplier / upcoming Nitro Orbs cadence.
pub(crate) fn program_rewards_request() -> Request {
    Request::Rest {
        key: Some(PROGRAM_REWARDS_KEY.to_owned()),
        method: reqwest::Method::GET,
        route: "/users/@me/program-rewards".to_owned(),
        body: None,
    }
}

/// `GET /users/@me/virtual-currency/total-redeemed` (module 150849 / 786953).
pub(crate) fn total_redeemed_request() -> Request {
    Request::Rest {
        key: Some(TOTAL_REDEEMED_KEY.to_owned()),
        method: reqwest::Method::GET,
        route: "/users/@me/virtual-currency/total-redeemed".to_owned(),
        body: None,
    }
}

/// `GET /users/@me/achievements/list?reward_type=orbs` (module 150849 / 12510).
pub(crate) fn achievements_list_request() -> Request {
    Request::Rest {
        key: Some(ACHIEVEMENTS_LIST_KEY.to_owned()),
        method: reqwest::Method::GET,
        route: "/users/@me/achievements/list?reward_type=orbs".to_owned(),
        body: None,
    }
}

/// `POST /users/@me/achievements/{id}/claim` (module 150849 / 12510).
pub(crate) fn claim_achievement_request(id: &str) -> Request {
    Request::Rest {
        key: Some(format!("{ACHIEVEMENTS_CLAIM_PREFIX}{id}")),
        method: reqwest::Method::POST,
        route: format!("/users/@me/achievements/{id}/claim"),
        body: Some(json!({})),
    }
}

/// `POST /users/@me/achievements/unread-ack` (module 150849 / 12510).
pub(crate) fn unread_ack_request() -> Request {
    Request::Rest {
        key: Some(ACHIEVEMENTS_UNREAD_ACK_KEY.to_owned()),
        method: reqwest::Method::POST,
        route: "/users/@me/achievements/unread-ack".to_owned(),
        body: Some(json!({})),
    }
}

/// `POST /virtual-currency/skus/{skuId}/redeem` (module 787844 / 979286): spend Orbs on a virtual-currency SKU
/// (e.g. a Social Layer Storefront coupon).
pub(crate) fn redeem_virtual_currency_sku_request(sku_id: &str) -> Request {
    Request::Rest {
        key: Some(format!("{REDEEM_SKU_PREFIX}{sku_id}")),
        method: reqwest::Method::POST,
        route: format!("/virtual-currency/skus/{sku_id}/redeem"),
        body: Some(json!({})),
    }
}

impl Root {
    /// Synchronizes Orbs virtual-currency balance across Orb Wallet, Shop, and Quests.
    pub(super) fn sync_orbs_balance(&mut self, balance: u64) {
        self.orb_wallet.balance = Some(balance);
        self.shop.balance = Some(i64::try_from(balance).unwrap_or(i64::MAX));
        self.quests.currency.balance = Some(balance);
        self.quests.currency.is_fetching_balance = false;
        self.quests.currency.fetch_balance_failed = false;
    }

    /// Returns the most up-to-date known Orbs balance across Wallet, Shop, and Quests stores.
    pub(super) fn effective_orbs_balance(&self) -> Option<u64> {
        self.orb_wallet
            .balance
            .or_else(|| self.shop.balance.and_then(|b| u64::try_from(b).ok()))
            .or(self.quests.currency.balance)
    }

    /// Applies a live `USER_DISCORD_ACHIEVEMENT_STATE_UPDATE` Gateway payload to Orb Wallet challenges.
    pub(super) fn apply_orb_achievement_gateway_update(&mut self, data: &Value) {
        let Some(id) = data["achievement_identifier"]
            .as_str()
            .or_else(|| data["id"].as_str())
        else {
            return;
        };
        let next = challenge_status_from_value(data);
        if let Some(status) = next {
            if let Some(ch) = self.orb_wallet.challenges.iter_mut().find(|c| c.id == id) {
                ch.status = status;
            } else if self.orb_wallet.open {
                let _ = self.requests.send(achievements_list_request());
            }
        } else {
            self.orb_wallet.challenges.retain(|c| c.id != id);
        }
    }

    /// Toggles the Orb Wallet Popout (`150849`) from Quest Home or Shop balance pill.
    pub(super) fn toggle_orb_wallet(&mut self, cx: &mut Context<Self>) {
        self.orb_wallet.open = !self.orb_wallet.open;
        if self.orb_wallet.open {
            if self.orb_wallet.balance.is_none()
                && let Some(bal) = self.effective_orbs_balance()
            {
                self.sync_orbs_balance(bal);
            }
            if self.orb_wallet.orb_multiplier <= 1.0 && self.premium() == PremiumType::Nitro {
                self.orb_wallet.orb_multiplier = 1.5;
            }
            self.orb_wallet.unclaimed_account = self.stores.account.email.is_none();
            self.orb_wallet.loading = self.orb_wallet.challenges.is_empty();
            self.orb_wallet.load_error = false;
            self.orb_wallet.claim_error = false;
            let _ = self.requests.send(balance_request());
            let _ = self.requests.send(total_redeemed_request());
            let _ = self.requests.send(achievements_list_request());
            let _ = self.requests.send(unread_ack_request());
            let _ = self.requests.send(program_rewards_request());
        }
        cx.notify();
    }

    /// Handles Orb Wallet REST answers (`balance`, `program-rewards`, `total-redeemed`, `achievements/list`, `claim`).
    pub(super) fn handle_orb_wallet_response(
        &mut self,
        key: &str,
        body: &Value,
        cx: &mut Context<Self>,
    ) {
        let (ok, inner) = super::unwrap_rest_response(body);
        let failed = !ok;
        if key == BALANCE_KEY {
            if !failed && let Some(bal) = inner["balance"].as_u64() {
                self.sync_orbs_balance(bal);
            }
            cx.notify();
        } else if key == PROGRAM_REWARDS_KEY {
            if !failed {
                if let Some(mult) = inner["orb_multiplier"]
                    .as_f64()
                    .or_else(|| inner["multiplier"].as_f64())
                    .filter(|&m| m >= 1.0)
                {
                    self.orb_wallet.orb_multiplier = mult as f32;
                }
                let next_orbs = inner["next_reward_amount"]
                    .as_u64()
                    .or_else(|| inner["next_orbs_amount"].as_u64());
                let next_days = inner["days_until_next_reward"]
                    .as_u64()
                    .or_else(|| inner["remaining_days"].as_u64())
                    .and_then(|d| u32::try_from(d).ok());
                if let (Some(orbs), Some(days)) = (next_orbs, next_days) {
                    self.orb_wallet.next_nitro_orbs_days = Some((orbs, days));
                }
            }
            cx.notify();
        } else if key == TOTAL_REDEEMED_KEY {
            if !failed && let Some(total) = inner["total_redeemed"].as_u64() {
                self.orb_wallet.total_redeemed = total;
            }
            cx.notify();
        } else if key == ACHIEVEMENTS_LIST_KEY {
            self.orb_wallet.loading = false;
            if failed {
                self.orb_wallet.load_error = true;
            } else {
                self.orb_wallet.load_error = false;
                if let Some(bal) = inner["balance"].as_u64() {
                    self.sync_orbs_balance(bal);
                }
                if inner["achievements"].is_array() {
                    self.orb_wallet.challenges = parse_orb_challenges(inner);
                }
            }
            cx.notify();
        } else if let Some(id) = key.strip_prefix(ACHIEVEMENTS_CLAIM_PREFIX) {
            let server_balance = inner["balance"].as_u64();
            if let Some(new_bal) =
                apply_achievement_claim_result(&mut self.orb_wallet, id, !failed, server_balance)
            {
                self.sync_orbs_balance(new_bal);
            }
            if !failed && server_balance.is_none() {
                let _ = self.requests.send(balance_request());
            }
            cx.notify();
        } else if let Some(sku_id) = key.strip_prefix(REDEEM_SKU_PREFIX) {
            if failed {
                if let Some(pending) = self.shop.coupon_redeeming.as_ref()
                    && pending.sku_id == sku_id
                {
                    self.shop.coupon_redeeming = None;
                }
                let msg = inner["message"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| dc_intl::t("5mlOCW"));
                self.put_app_toast(msg.to_owned(), false, cx);
            } else if let Some(pending) = self.shop.coupon_redeeming.take()
                && pending.sku_id == sku_id
            {
                if let Some(bal) = self.effective_orbs_balance() {
                    self.sync_orbs_balance(bal.saturating_sub(pending.orb_price));
                }
                let _ = self.requests.send(balance_request());
                // Module 787844 -> 783481: refetch storefront & show coupon purchase complete modal.
                self.requested
                    .remove(&super::shop::game_shop::storefront_key(
                        &pending.application_id,
                    ));
                self.shop_request(
                    &super::shop::game_shop::storefront_key(&pending.application_id),
                    super::shop::game_shop::storefront_route(&pending.application_id),
                );
                self.shop.coupon_complete = Some(super::shop::game_shop::CouponCompleteModal {
                    application_id: pending.application_id,
                    application_name: pending.application_name,
                    sku_id: pending.sku_id,
                    discount_percent: pending.discount_percent,
                    surface: pending.surface,
                });
            }
            cx.notify();
        }
    }

    /// Modal/popout layer for the 340px Orb Wallet (`150849`) & `"{orbAmount} Orbs, delivered"` modal (`717983`).
    pub(super) fn orb_wallet_layer(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if let Some((orb_amount, is_gifting)) = self.orb_wallet.delivered_modal {
            // Module 717983 (`NitroOrbsBonusDefaultModal` / `NitroOrbsBonusGiftingModal`:
            // `O2/Bj8`, `qiZPb6`, `AnlV9W`, `OhOWfI`, `PDTjLN`; `480px`, `nitro-pink` gradient header).
            let title = dc_intl::format("O2/Bj8", &[("orbAmount", Arg::Num(orb_amount as f64))]);
            let subtitle = dc_intl::format("qiZPb6", &[("orbAmount", Arg::Num(orb_amount as f64))]);
            let card = div()
                .id("nitro-orbs-delivered-modal")
                .w(px(480.))
                .rounded(px(16.))
                .overflow_hidden()
                .border_1()
                .border_color(color("--border-subtle"))
                .bg(color("--background-surface-high"))
                .flex()
                .flex_col()
                .on_click(|_, _, cx| cx.stop_propagation())
                .child(
                    div()
                        .relative()
                        .w_full()
                        .h(px(180.))
                        .bg(linear_gradient(
                            135.,
                            linear_color_stop(rgba(0xb845c1ff), 0.),
                            linear_color_stop(rgba(0x5865f2ff), 1.),
                        ))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            div()
                                .size(px(88.))
                                .rounded_full()
                                .bg(rgba(0xffffff22))
                                .border_2()
                                .border_color(rgba(0xffffff55))
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(icon("shop_orb_18", 48., "--white")),
                        )
                        .child(
                            div()
                                .id("nitro-orbs-delivered-close")
                                .absolute()
                                .top(px(12.))
                                .right(px(12.))
                                .size(px(30.))
                                .rounded_full()
                                .bg(rgba(0x00000044))
                                .hover(|s| s.bg(rgba(0x00000066)))
                                .cursor_pointer()
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(icon("modal_close", 16., "--white"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.orb_wallet.delivered_modal = None;
                                    cx.notify();
                                })),
                        ),
                )
                .child(
                    div()
                        .p(px(28.))
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(10.))
                        .child(
                            div()
                                .text_center()
                                .text_size(px(22.))
                                .line_height(px(28.))
                                .font_weight(FontWeight(700.))
                                .text_color(color("--text-strong"))
                                .child(title),
                        )
                        .child(
                            div()
                                .text_center()
                                .text_size(px(14.))
                                .line_height(px(20.))
                                .text_color(color("--text-muted"))
                                .child(subtitle),
                        )
                        .child(
                            div()
                                .mt(px(16.))
                                .w_full()
                                .flex()
                                .items_center()
                                .gap(px(10.))
                                .child(
                                    div()
                                        .id("nitro-orbs-delivered-secondary")
                                        .flex_1()
                                        .h(px(40.))
                                        .rounded(px(8.))
                                        .bg(color("--control-secondary-background-default"))
                                        .hover(|s| {
                                            s.bg(color("--control-secondary-background-hover"))
                                        })
                                        .cursor_pointer()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_size(px(14.))
                                        .font_weight(FontWeight(600.))
                                        .text_color(color("--text-strong"))
                                        .child(if is_gifting {
                                            dc_intl::t("OhOWfI")
                                        } else {
                                            dc_intl::t("AnlV9W")
                                        })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.orb_wallet.delivered_modal = None;
                                            if is_gifting {
                                                this.quests_open_orbs_shop(cx);
                                            } else {
                                                this.open_nitro(cx);
                                            }
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    div()
                                        .id("nitro-orbs-delivered-primary")
                                        .flex_1()
                                        .h(px(40.))
                                        .rounded(px(8.))
                                        .bg(color("--control-primary-background-default"))
                                        .hover(|s| {
                                            s.bg(color("--control-primary-background-hover"))
                                        })
                                        .cursor_pointer()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_size(px(14.))
                                        .font_weight(FontWeight(600.))
                                        .text_color(color("--white"))
                                        .child(if is_gifting {
                                            dc_intl::t("PDTjLN")
                                        } else {
                                            dc_intl::t("OhOWfI")
                                        })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.orb_wallet.delivered_modal = None;
                                            if !is_gifting {
                                                this.quests_open_orbs_shop(cx);
                                            }
                                            cx.notify();
                                        })),
                                ),
                        ),
                );
            return Some(
                deferred(
                    div()
                        .id("nitro-orbs-delivered-backdrop")
                        .occlude()
                        .absolute()
                        .inset_0()
                        .bg(rgba(0x000000b8))
                        .flex()
                        .items_center()
                        .justify_center()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.orb_wallet.delivered_modal = None;
                            cx.notify();
                        }))
                        .child(card),
                )
                .with_priority(98)
                .into_any_element(),
            );
        }
        if !self.orb_wallet.open {
            return None;
        }
        let wallet = &self.orb_wallet;
        let is_nitro = self.premium() == PremiumType::Nitro;
        let balance_val = self.effective_orbs_balance().unwrap_or(0);
        let multiplier = if wallet.orb_multiplier > 1.0 {
            wallet.orb_multiplier
        } else {
            1.5
        };
        let on_orbs_shop = self.shop_active() && self.shop.tab == super::shop::Tab::Orbs;
        let challenges_scroll = wallet.challenges_scroll.clone();

        let balance_aria = if wallet.loading && self.effective_orbs_balance().is_none() {
            dc_intl::t("cKwv4k").to_owned()
        } else {
            dc_intl::format("zPaLL9", &[("balance", Arg::Num(balance_val as f64))])
        };

        // Primary CTA card (`eP`): Nitro subscribers always get Orbs Shop / Earn Quests CTAs (never "Get Nitro");
        // non-Nitro gets the Nitro Upsell.
        let primary_card = (!wallet.primary_card_dismissed).then(|| {
            if is_nitro {
                let high_balance = balance_val >= 1400;
                div()
                    .mx(px(16.))
                    .p(px(14.))
                    .rounded(px(10.))
                    .border_1()
                    .border_color(color("--border-subtle"))
                    .bg(linear_gradient(
                        135.,
                        linear_color_stop(rgba(0x5865f233), 0.),
                        linear_color_stop(rgba(0x2b2d31ff), 1.),
                    ))
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex()
                            .items_start()
                            .justify_between()
                            .gap(px(8.))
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
                                            .font_weight(FontWeight(700.))
                                            .text_color(color("--text-strong"))
                                            .child(if high_balance {
                                                dc_intl::t("v8QrJf")
                                            } else {
                                                dc_intl::t("H57f41")
                                            }),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(12.))
                                            .line_height(px(16.))
                                            .text_color(color("--text-default"))
                                            .child(dc_intl::t("HACucK")),
                                    ),
                            )
                            .child(
                                div()
                                    .id("orb-wallet-dismiss-primary")
                                    .flex_none()
                                    .cursor_pointer()
                                    .size(px(22.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(icon("modal_close", 14., "--icon-subtle"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.orb_wallet.primary_card_dismissed = true;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .id("orb-wallet-redeem-cta")
                            .cursor_pointer()
                            .w_full()
                            .h(px(32.))
                            .rounded(px(6.))
                            .bg(color("--control-primary-background-default"))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(13.))
                            .font_weight(FontWeight(600.))
                            .text_color(color("--white"))
                            .child(if high_balance {
                                dc_intl::t("7raRgL")
                            } else {
                                dc_intl::t("pWG4ze")
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.orb_wallet.open = false;
                                if high_balance || !on_orbs_shop {
                                    this.quests_open_orbs_shop(cx);
                                } else {
                                    this.open_quests(cx);
                                }
                            })),
                    )
            } else {
                let upsell_copy =
                    dc_intl::format("Ba/7wO", &[("multiplier", Arg::Num(f64::from(multiplier)))]);
                div()
                    .mx(px(16.))
                    .p(px(14.))
                    .rounded(px(10.))
                    .border_1()
                    .border_color(rgba(0xeb459e66))
                    .bg(linear_gradient(
                        135.,
                        linear_color_stop(rgba(0xeb459e33), 0.),
                        linear_color_stop(rgba(0x5865f233), 1.),
                    ))
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex()
                            .items_start()
                            .justify_between()
                            .gap(px(8.))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap(px(4.))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(6.))
                                            .child(icon("nitro_wheel", 14., "--white"))
                                            .child(
                                                div()
                                                    .text_size(px(11.))
                                                    .font_weight(FontWeight(700.))
                                                    .text_color(color("--text-strong"))
                                                    .child(dc_intl::t("FkfrRH").to_uppercase()),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(14.))
                                            .font_weight(FontWeight(700.))
                                            .text_color(color("--text-strong"))
                                            .child(dc_intl::t("ZqCAos")),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(12.))
                                            .line_height(px(16.))
                                            .text_color(color("--text-default"))
                                            .child(upsell_copy),
                                    ),
                            )
                            .child(
                                div()
                                    .id("orb-wallet-dismiss-upsell")
                                    .flex_none()
                                    .cursor_pointer()
                                    .size(px(22.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(icon("modal_close", 14., "--icon-subtle"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.orb_wallet.primary_card_dismissed = true;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .id("orb-wallet-get-nitro")
                            .cursor_pointer()
                            .w_full()
                            .h(px(32.))
                            .rounded(px(6.))
                            .bg(color("--control-primary-background-default"))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(13.))
                            .font_weight(FontWeight(600.))
                            .text_color(color("--white"))
                            .child(dc_intl::t("U9UQJE"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.orb_wallet.open = false;
                                this.open_orb_multiplier_modal(cx);
                            })),
                    )
            }
        });

        let mult_pill_label = if is_nitro {
            dc_intl::format("OHLdjq", &[("multiplier", Arg::Num(f64::from(multiplier)))])
        } else {
            dc_intl::format("WOMrJf", &[("multiplier", Arg::Num(f64::from(multiplier)))])
        };

        let challenges_body: AnyElement = if wallet.load_error {
            div()
                .id("orb-challenges-retry")
                .cursor_pointer()
                .px(px(12.))
                .py(px(16.))
                .text_center()
                .text_size(px(13.))
                .line_height(px(18.))
                .text_color(color("--text-muted"))
                .child(dc_intl::format("ggLzeg", &[]))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.orb_wallet.load_error = false;
                    this.orb_wallet.loading = true;
                    let _ = this.requests.send(achievements_list_request());
                    cx.notify();
                }))
                .into_any_element()
        } else if wallet.loading {
            div()
                .px(px(8.))
                .py(px(6.))
                .flex()
                .flex_col()
                .gap(px(8.))
                .children((0..3).map(|_| {
                    div()
                        .h(px(44.))
                        .rounded(px(8.))
                        .bg(color("--background-base-lowest"))
                }))
                .into_any_element()
        } else if wallet.challenges.is_empty()
            || wallet
                .challenges
                .iter()
                .all(|c| c.status == ChallengeStatus::Claimed)
        {
            div()
                .px(px(12.))
                .py(px(18.))
                .flex()
                .flex_col()
                .items_center()
                .gap(px(4.))
                .child(icon("circle_check", 24., "--status-positive"))
                .child(
                    div()
                        .text_size(px(14.))
                        .font_weight(FontWeight(700.))
                        .text_color(color("--text-strong"))
                        .child(dc_intl::t("xOP5OP")),
                )
                .child(
                    div()
                        .text_center()
                        .text_size(px(12.))
                        .line_height(px(16.))
                        .text_color(color("--text-muted"))
                        .child(dc_intl::t("XW2CuY")),
                )
                .into_any_element()
        } else {
            let claiming_ids = wallet.claiming_ids.clone();
            div()
                .relative()
                .max_h(px(220.))
                .child(
                    div()
                        .id("orb-wallet-challenges-scroll")
                        .max_h(px(220.))
                        .overflow_y_scroll()
                        .track_scroll(&challenges_scroll)
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .children(wallet.challenges.iter().enumerate().map(|(idx, ch)| {
                            let ch_id = ch.id.clone();
                            let status = ch.status;
                            let claiming = claiming_ids.contains(&ch_id);
                            let sub_text = match status {
                                ChallengeStatus::Claimable => dc_intl::format_runs(
                                    "h2qWpS",
                                    &[("orbAmount", Arg::Num(ch.orb_amount as f64))],
                                )
                                .into_iter()
                                .filter(|(_, hook)| hook.as_deref() != Some("orbIconHook"))
                                .map(|(s, _)| s)
                                .collect::<String>(),
                                ChallengeStatus::Claimed => dc_intl::t("k6h2J3").to_owned(),
                                ChallengeStatus::InProgress => dc_intl::format_runs(
                                    "B8Fxns",
                                    &[("orbAmount", Arg::Num(ch.orb_amount as f64))],
                                )
                                .into_iter()
                                .filter(|(_, hook)| hook.as_deref() != Some("orbIconHook"))
                                .map(|(s, _)| s)
                                .collect::<String>(),
                            };
                            div()
                                .id(format!("orb-challenge-row-{idx}"))
                                .px(px(8.))
                                .py(px(8.))
                                .rounded(px(8.))
                                .bg(color("--background-base-lower"))
                                .when(status == ChallengeStatus::InProgress, |row| {
                                    row.cursor_pointer()
                                        .hover(|s| s.bg(color("--background-mod-subtle")))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.orb_wallet.open = false;
                                            this.open_quests(cx);
                                        }))
                                })
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(10.))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .flex()
                                        .items_center()
                                        .gap(px(10.))
                                        .child(
                                            div()
                                                .flex_none()
                                                .size(px(36.))
                                                .rounded(px(8.))
                                                .border_1()
                                                .border_color(
                                                    if status == ChallengeStatus::InProgress {
                                                        color("--border-subtle")
                                                    } else {
                                                        color("--status-positive")
                                                    },
                                                )
                                                .bg(color("--background-base-lowest"))
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .child(icon("shop_orb_18", 18., "--text-strong")),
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
                                                        .text_size(px(13.))
                                                        .font_weight(FontWeight(600.))
                                                        .text_color(color("--text-strong"))
                                                        .truncate()
                                                        .child(ch.title.clone()),
                                                )
                                                .child(
                                                    div()
                                                        .text_size(px(12.))
                                                        .text_color(color("--text-muted"))
                                                        .truncate()
                                                        .child(sub_text),
                                                ),
                                        ),
                                )
                                .child(match status {
                                    ChallengeStatus::Claimable => div()
                                        .id(format!("orb-challenge-claim-{idx}"))
                                        .flex_none()
                                        .px(px(12.))
                                        .h(px(28.))
                                        .rounded(px(6.))
                                        .bg(color("--control-primary-background-default"))
                                        .when(claiming, |btn| btn.opacity(0.55).cursor_not_allowed())
                                        .when(!claiming, |btn| {
                                            btn.cursor_pointer()
                                                .hover(|s| {
                                                    s.bg(color("--control-primary-background-hover"))
                                                })
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    if !this
                                                        .orb_wallet
                                                        .claiming_ids
                                                        .insert(ch_id.clone())
                                                    {
                                                        return;
                                                    }
                                                    this.orb_wallet.claim_error = false;
                                                    let _ = this.requests.send(
                                                        claim_achievement_request(&ch_id),
                                                    );
                                                    cx.notify();
                                                }))
                                        })
                                        .flex()
                                        .items_center()
                                        .text_size(px(12.))
                                        .font_weight(FontWeight(600.))
                                        .text_color(color("--white"))
                                        .child(dc_intl::t("WmfVjs"))
                                        .into_any_element(),
                                    ChallengeStatus::Claimed => {
                                        icon("circle_check", 16., "--status-positive")
                                            .into_any_element()
                                    }
                                    ChallengeStatus::InProgress => {
                                        icon("shop_arrow_right", 14., "--icon-subtle")
                                            .into_any_element()
                                    }
                                })
                        })),
                )
                .child(crate::ui::settings::auto_scrollbar(challenges_scroll))
                .into_any_element()
        };

        let redeemed_label = dc_intl::format(
            "B5tZXw",
            &[("orbAmount", Arg::Num(wallet.total_redeemed as f64))],
        );

        Some(
            deferred(
                div()
                    .id("orb-wallet-backdrop")
                    .occlude()
                    .absolute()
                    .inset_0()
                    .bg(rgba(0x00000080))
                    .flex()
                    .items_center()
                    .justify_center()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.orb_wallet.open = false;
                        cx.notify();
                    }))
                    .child(
                        div()
                            .id("orb-wallet-popout")
                            .aria_label(balance_aria)
                            .w(px(340.))
                            .rounded(px(12.))
                            .border_1()
                            .border_color(color("--border-subtle"))
                            .bg(color("--background-surface-high"))
                            .py(px(16.))
                            .flex()
                            .flex_col()
                            .gap(px(14.))
                            .on_click(|_, _, cx| cx.stop_propagation())
                            // Header: Orb icon + balance + title + close
                            .child(
                                div()
                                    .px(px(16.))
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(10.))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .flex()
                                            .items_center()
                                            .gap(px(12.))
                                            .child(
                                                div()
                                                    .flex_none()
                                                    .size(px(44.))
                                                    .rounded_full()
                                                    .bg(rgba(0x5865f22a))
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .child(icon(
                                                        "shop_orb_18",
                                                        26.,
                                                        "--text-strong",
                                                    )),
                                            )
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .flex()
                                                    .flex_col()
                                                    .child(
                                                        div()
                                                            .text_size(px(11.))
                                                            .font_weight(FontWeight(700.))
                                                            .text_color(color("--text-muted"))
                                                            .child(
                                                                dc_intl::t("XKj5L9").to_uppercase(),
                                                            ),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_size(px(24.))
                                                            .line_height(px(28.))
                                                            .font_weight(FontWeight(700.))
                                                            .text_color(color("--text-strong"))
                                                            .child(
                                                                super::plugin_hooks::questify::formats_orbs_balance(
                                                                    balance_val,
                                                                ),
                                                            ),
                                                    )
                                                    .children(wallet.next_nitro_orbs_days.map(
                                                        |(orbs, days)| {
                                                            div()
                                                                .text_size(px(11.))
                                                                .text_color(color("--text-muted"))
                                                                .child(dc_intl::format(
                                                                    "04j3XV",
                                                                    &[
                                                                        (
                                                                            "orbAmount",
                                                                            Arg::Num(orbs as f64),
                                                                        ),
                                                                        (
                                                                            "days",
                                                                            Arg::Num(f64::from(
                                                                                days,
                                                                            )),
                                                                        ),
                                                                    ],
                                                                ))
                                                        },
                                                    )),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .id("orb-wallet-close")
                                            .aria_label(dc_intl::t("cpT0Cq"))
                                            .flex_none()
                                            .size(px(28.))
                                            .rounded(px(6.))
                                            .cursor_pointer()
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .child(icon("modal_close", 16., "--icon-subtle"))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.orb_wallet.open = false;
                                                cx.notify();
                                            })),
                                    ),
                            )
                            .when(wallet.unclaimed_account, |col| {
                                col.child(
                                    div()
                                        .mx(px(16.))
                                        .p(px(10.))
                                        .rounded(px(8.))
                                        .border_1()
                                        .border_color(color("--status-warning"))
                                        .bg(rgba(0xf0b2321a))
                                        .flex()
                                        .flex_col()
                                        .gap(px(2.))
                                        .child(
                                            div()
                                                .text_size(px(12.))
                                                .font_weight(FontWeight(600.))
                                                .text_color(color("--text-strong"))
                                                .child(dc_intl::t("qxk9zo")),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(11.))
                                                .text_color(color("--text-muted"))
                                                .child(dc_intl::t("gP/vPe")),
                                        ),
                                )
                            })
                            .children(primary_card)
                            // Active Challenges section
                            .child(
                                div()
                                    .border_t_1()
                                    .border_b_1()
                                    .border_color(color("--border-subtle"))
                                    .px(px(12.))
                                    .py(px(12.))
                                    .flex()
                                    .flex_col()
                                    .gap(px(10.))
                                    .child(
                                        div()
                                            .px(px(4.))
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .gap(px(8.))
                                            .child(
                                                div()
                                                    .text_size(px(12.))
                                                    .font_weight(FontWeight(700.))
                                                    .text_color(color("--text-muted"))
                                                    .child(dc_intl::t("H6Ny8N").to_uppercase()),
                                            )
                                            .child(
                                                div()
                                                    .id("orb-wallet-multiplier-pill")
                                                    .cursor_pointer()
                                                    .hover(|s| s.opacity(0.9))
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.orb_wallet.open = false;
                                                        this.open_orb_multiplier_modal(cx);
                                                    }))
                                                    .px(px(8.))
                                                    .py(px(2.))
                                                    .rounded_full()
                                                    .bg(linear_gradient(
                                                        90.,
                                                        linear_color_stop(rgba(0xeb459eff), 0.),
                                                        linear_color_stop(rgba(0x5865f2ff), 1.),
                                                    ))
                                                    .text_size(px(11.))
                                                    .font_weight(FontWeight(700.))
                                                    .text_color(color("--white"))
                                                    .child(mult_pill_label),
                                            ),
                                    )
                                    .when(wallet.claim_error, |col| {
                                        col.child(
                                            div()
                                                .rounded(px(6.))
                                                .border_1()
                                                .border_color(color("--status-danger"))
                                                .bg(rgba(0xda373c1a))
                                                .px(px(10.))
                                                .py(px(6.))
                                                .text_size(px(12.))
                                                .text_color(color("--text-feedback-critical"))
                                                .child(dc_intl::t("FYb5rH")),
                                        )
                                    })
                                    .child(challenges_body),
                            )
                            // Footer: Quests & Shop buttons + redeemed count + Need help?
                            .child(
                                div()
                                    .px(px(16.))
                                    .flex()
                                    .flex_col()
                                    .gap(px(10.))
                                    .child(
                                        div()
                                            .flex()
                                            .gap(px(8.))
                                            .child(
                                                div()
                                                    .id("orb-wallet-open-quests")
                                                    .flex_1()
                                                    .cursor_pointer()
                                                    .h(px(34.))
                                                    .rounded(px(6.))
                                                    .bg(color(
                                                        "--control-secondary-background-default",
                                                    ))
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .text_size(px(13.))
                                                    .font_weight(FontWeight(600.))
                                                    .text_color(color(
                                                        "--control-secondary-text-default",
                                                    ))
                                                    .child(dc_intl::t("JALI2K"))
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.orb_wallet.open = false;
                                                        this.open_quests(cx);
                                                    })),
                                            )
                                            .when(!on_orbs_shop, |row| {
                                                row.child(
                                                    div()
                                                        .id("orb-wallet-open-shop")
                                                        .flex_1()
                                                        .cursor_pointer()
                                                        .h(px(34.))
                                                        .rounded(px(6.))
                                                        .bg(color(
                                                            "--control-secondary-background-default",
                                                        ))
                                                        .flex()
                                                        .items_center()
                                                        .justify_center()
                                                        .text_size(px(13.))
                                                        .font_weight(FontWeight(600.))
                                                        .text_color(color(
                                                            "--control-secondary-text-default",
                                                        ))
                                                        .child(dc_intl::t("pWG4ze"))
                                                        .on_click(cx.listener(|this, _, _, cx| {
                                                            this.orb_wallet.open = false;
                                                            this.quests_open_orbs_shop(cx);
                                                        })),
                                                )
                                            }),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .gap(px(6.))
                                            .text_size(px(11.))
                                            .text_color(color("--text-muted"))
                                            .child(redeemed_label)
                                            .child("•")
                                            .child(
                                                div()
                                                    .id("orb-wallet-help")
                                                    .cursor_pointer()
                                                    .text_color(color("--text-link"))
                                                    .child(dc_intl::t("5qZv9E"))
                                                    .on_click(|_, _, cx| {
                                                        cx.open_url(ORBS_HELP_URL);
                                                    }),
                                            ),
                                    ),
                            ),
                    ),
            )
            .with_priority(96)
            .into_any_element(),
        )
    }

    /// Capture harness: `orb-wallet [active|cleared|error|unclaimed|close]` (module 150849).
    #[cfg(feature = "capture")]
    pub(crate) fn script_orb_wallet(&mut self, arg: &str, cx: &mut Context<Self>) -> String {
        match arg.trim() {
            "close" => {
                self.orb_wallet.open = false;
                cx.notify();
                "orb-wallet: closed".to_owned()
            }
            "delivered" | "delivered-gift" => {
                self.orb_wallet.open = false;
                self.orb_wallet.delivered_modal = Some((1200, arg.trim() == "delivered-gift"));
                cx.notify();
                format!("orb-wallet: {}", arg.trim())
            }
            "cleared" => {
                self.orb_wallet = OrbWalletState {
                    open: true,
                    balance: Some(1850),
                    total_redeemed: 4200,
                    next_nitro_orbs_days: Some((300, 5)),
                    orb_multiplier: 1.5,
                    ..OrbWalletState::default()
                };
                cx.notify();
                "orb-wallet: cleared".to_owned()
            }
            "error" => {
                self.orb_wallet = OrbWalletState {
                    open: true,
                    load_error: true,
                    balance: Some(600),
                    total_redeemed: 1200,
                    orb_multiplier: 1.5,
                    ..OrbWalletState::default()
                };
                cx.notify();
                "orb-wallet: error".to_owned()
            }
            "unclaimed" => {
                self.orb_wallet = OrbWalletState {
                    open: true,
                    balance: Some(250),
                    orb_multiplier: 1.5,
                    primary_card_dismissed: true,
                    unclaimed_account: true,
                    challenges: vec![OrbChallenge {
                        id: "ach_1".to_owned(),
                        title: "Complete your first Quest".to_owned(),
                        orb_amount: 300,
                        status: ChallengeStatus::InProgress,
                    }],
                    ..OrbWalletState::default()
                };
                cx.notify();
                "orb-wallet: unclaimed".to_owned()
            }
            _ => {
                self.orb_wallet = OrbWalletState {
                    open: true,
                    balance: Some(1650),
                    total_redeemed: 2400,
                    next_nitro_orbs_days: Some((300, 4)),
                    orb_multiplier: 1.5,
                    challenges: vec![
                        OrbChallenge {
                            id: "ach_1".to_owned(),
                            title: "Complete a Video Quest".to_owned(),
                            orb_amount: 500,
                            status: ChallengeStatus::Claimable,
                        },
                        OrbChallenge {
                            id: "ach_2".to_owned(),
                            title: "Play 15 min of a Quest game".to_owned(),
                            orb_amount: 700,
                            status: ChallengeStatus::InProgress,
                        },
                    ],
                    ..OrbWalletState::default()
                };
                cx.notify();
                "orb-wallet: active".to_owned()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_orb_challenges_handles_real_fields_and_integer_statuses() {
        let payload = json!({
            "achievements": [
                {
                    "achievement_identifier": "ach_in_progress",
                    "name": "Watch 5 minutes",
                    "orb_amount": 150,
                    "status": 1
                },
                {
                    "achievement_identifier": "ach_claimable",
                    "title": "Finish Quest",
                    "reward_amount": 500,
                    "status": 2
                },
                {
                    "id": "ach_claimed_legacy",
                    "title": "Already Done",
                    "reward_amount": 250,
                    "status": 3
                },
                {
                    "achievement_identifier": "ach_ineligible",
                    "title": "Hidden Ineligible",
                    "reward_amount": 999,
                    "status": 4
                }
            ]
        });
        let list = parse_orb_challenges(&payload);
        assert_eq!(list.len(), 3);
        assert_eq!(list[0].id, "ach_in_progress");
        assert_eq!(list[0].title, "Watch 5 minutes");
        assert_eq!(list[0].orb_amount, 150);
        assert_eq!(list[0].status, ChallengeStatus::InProgress);
        assert_eq!(list[1].id, "ach_claimable");
        assert_eq!(list[1].status, ChallengeStatus::Claimable);
        assert_eq!(list[2].id, "ach_claimed_legacy");
        assert_eq!(list[2].status, ChallengeStatus::Claimed);
    }

    #[test]
    fn claim_achievement_result_never_double_counts() {
        let mut wallet = OrbWalletState {
            balance: Some(1000),
            challenges: vec![OrbChallenge {
                id: "ach_1".to_owned(),
                title: "Challenge".to_owned(),
                orb_amount: 500,
                status: ChallengeStatus::Claimable,
            }],
            ..OrbWalletState::default()
        };
        wallet.claiming_ids.insert("ach_1".to_owned());
        assert_eq!(apply_achievement_claim_result(&mut wallet, "ach_1", false, None), None);
        assert!(wallet.claim_error);
        assert!(!wallet.claiming_ids.contains("ach_1"));
        assert_eq!(wallet.challenges[0].status, ChallengeStatus::Claimable);

        wallet.claiming_ids.insert("ach_1".to_owned());
        let first = apply_achievement_claim_result(&mut wallet, "ach_1", true, None);
        assert_eq!(first, Some(1500));
        assert!(!wallet.claim_error);
        assert_eq!(wallet.challenges[0].status, ChallengeStatus::Claimed);
        wallet.balance = first;

        let second = apply_achievement_claim_result(&mut wallet, "ach_1", true, None);
        assert_eq!(second, Some(1500));

        let authoritative = apply_achievement_claim_result(&mut wallet, "ach_1", true, Some(1650));
        assert_eq!(authoritative, Some(1650));
    }
}
