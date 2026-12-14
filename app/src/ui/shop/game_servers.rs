//! Shop "Game Servers BETA" tab (`GET /storefront/collections/applications`,
//! `GET /users/@me/game-servers`, `GET /users/@me/game-server-regions`,
//! and `POST /users/@me/game-servers/{id}/wake`).

use super::super::discover::text;
use super::super::{Root, color, icon};
use super::{beta_badge, data};
use gpui::{
    AnyElement, ClipboardItem, Context, FontWeight, IntoElement, SharedString, Window, deferred,
    div, img, prelude::*, px, rgba,
};
use serde_json::Value;
use std::collections::HashSet;

pub(super) const GAME_SERVERS_APP_ID: &str = "1340102344645283891";
pub(super) const MY_SERVERS_ROUTE: &str = "/users/@me/game-servers";
pub(super) const REGIONS_ROUTE: &str = "/users/@me/game-server-regions";

pub(super) fn catalog_route() -> String {
    format!(
        "/storefront/collections/applications?application_id={GAME_SERVERS_APP_ID}&locale={}&with_bundled_skus=true&include_google_sku_ids=false&include_unpublished_products=false&include_unpublished_collections=false&sku_types=5&sku_types=6&include_pricing=true",
        data::LOCALE
    )
}

pub(super) fn wake_route(id: &str) -> String {
    format!("/users/@me/game-servers/{id}/wake")
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct GameServerPlan {
    pub sku_id: String,
    pub name: String,
    pub description: Option<String>,
    pub specs: Option<String>,
    pub price_text: Option<String>,
    pub amount: Option<i64>,
    pub currency: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct GameServerGame {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    pub cover_url: Option<String>,
    pub starting_price: Option<String>,
    pub plans: Vec<GameServerPlan>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum GameServerStatus {
    Online,
    Starting,
    Sleeping,
    Offline,
    Unknown(String),
}

impl GameServerStatus {
    pub(super) fn parse(value: &Value) -> Self {
        if let Some(code) = value.as_i64() {
            return match code {
                1 => Self::Online,
                2 => Self::Offline,
                3 => Self::Sleeping,
                4 => Self::Starting,
                other => Self::Unknown(format!("Status {other}")),
            };
        }
        let raw = value.as_str().unwrap_or_default().trim();
        match raw.to_ascii_uppercase().as_str() {
            "ONLINE" | "RUNNING" | "ACTIVE" | "STARTED" | "READY" => Self::Online,
            "STARTING" | "PROVISIONING" | "BOOTING" | "WAKING" => Self::Starting,
            "SLEEPING" | "IDLE" | "HIBERNATING" => Self::Sleeping,
            "OFFLINE" | "STOPPED" | "INACTIVE" => Self::Offline,
            "" => Self::Offline,
            _ => Self::Unknown(raw.to_owned()),
        }
    }

    pub(super) fn label(&self) -> String {
        match self {
            Self::Online => "Online".to_owned(),
            Self::Starting => "Starting".to_owned(),
            Self::Sleeping => dc_intl::t("y0z8ZO").to_owned(),
            Self::Offline => dc_intl::t("Vv0abJ").to_owned(),
            Self::Unknown(raw) => raw.clone(),
        }
    }

    pub(super) fn can_wake(&self) -> bool {
        matches!(self, Self::Sleeping | Self::Offline)
    }

    fn dot_rgb(&self) -> u32 {
        match self {
            Self::Online => 0x23a55aff,
            Self::Starting => 0xf0b232ff,
            Self::Sleeping => 0x5865f2ff,
            Self::Offline | Self::Unknown(_) => 0x80848eff,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct UserGameServer {
    pub id: String,
    pub name: String,
    pub game_name: Option<String>,
    pub status: GameServerStatus,
    pub ip: Option<String>,
    pub players_online: Option<u64>,
    pub max_players: Option<u64>,
    pub region: Option<String>,
}

#[derive(Default)]
pub(in crate::ui) struct GameServersState {
    pub(super) catalog: Vec<GameServerGame>,
    pub(super) my_servers: Vec<UserGameServer>,
    pub regions: Vec<String>,
    pub catalog_loaded: bool,
    pub my_servers_loaded: bool,
    pub regions_loaded: bool,
    pub plans_modal_game_id: Option<String>,
    pub waking: HashSet<String>,
}

impl GameServersState {
    pub(in crate::ui) fn prune_plans_modal(&mut self) {
        if let Some(game_id) = self.plans_modal_game_id.as_deref()
            && !self.catalog.iter().any(|game| game.id == game_id)
        {
            self.plans_modal_game_id = None;
        }
    }
}

fn non_empty_str(value: &Value) -> Option<&str> {
    value.as_str().map(str::trim).filter(|s| !s.is_empty())
}

fn resolve_asset_url(app_id: &str, raw: Option<&str>) -> Option<String> {
    let raw = raw.map(str::trim).filter(|s| !s.is_empty())?;
    if raw.starts_with("http://") || raw.starts_with("https://") {
        return Some(raw.to_owned());
    }
    Some(format!("https://cdn.discordapp.com/app-assets/{app_id}/{raw}.png"))
}

fn first_asset_url(app_id: &str, value: &Value) -> Option<String> {
    for key in [
        "banner_asset",
        "wide_banner_url",
        "header_background_image_url",
        "background_image_url",
        "cover_image_url",
        "cover_image",
        "image_url",
        "image_asset",
        "logo_url",
        "logo_asset",
        "icon",
    ] {
        if let Some(url) = resolve_asset_url(app_id, value[key].as_str()) {
            return Some(url);
        }
        if let Some(id) = non_empty_str(&value[key]["id"]) {
            return resolve_asset_url(app_id, Some(id));
        }
        if let Some(asset) = non_empty_str(&value[key]["asset"]) {
            return resolve_asset_url(app_id, Some(asset));
        }
    }
    if let Some(hash) = non_empty_str(&value["unpublished_asset_hash"]) {
        return resolve_asset_url(app_id, Some(hash));
    }
    None
}

fn extract_price(value: &Value) -> Option<(i64, String)> {
    let direct = &value["price"];
    if let (Some(amount), Some(currency)) = (direct["amount"].as_i64(), non_empty_str(&direct["currency"])) {
        return Some((amount, currency.to_owned()));
    }
    for price_key in ["0", "4"] {
        let country_prices = &value["prices"][price_key]["country_prices"]["prices"];
        if let Some(first) = country_prices.as_array().and_then(|arr| arr.first())
            && let (Some(amount), Some(currency)) =
                (first["amount"].as_i64(), non_empty_str(&first["currency"]))
        {
            return Some((amount, currency.to_owned()));
        }
    }
    if let Some(prices) = value["prices"].as_object() {
        for entry in prices.values() {
            if let Some(first) = entry["country_prices"]["prices"].as_array().and_then(|a| a.first())
                && let (Some(amount), Some(currency)) =
                    (first["amount"].as_i64(), non_empty_str(&first["currency"]))
            {
                return Some((amount, currency.to_owned()));
            }
            if let (Some(amount), Some(currency)) =
                (entry["amount"].as_i64(), non_empty_str(&entry["currency"]))
            {
                return Some((amount, currency.to_owned()));
            }
        }
    }
    None
}

fn extract_specs(value: &Value) -> Option<String> {
    let meta = value
        .get("tenant_metadata")
        .and_then(|t| t.get("game_server").or_else(|| t.get("guild_product")).or(Some(t)));
    let mut parts = Vec::new();
    if let Some(m) = meta {
        if let Some(players) = m["max_players"].as_u64().or_else(|| m["player_cap"].as_u64()) {
            parts.push(format!("{players} players"));
        }
        if let Some(ram) = non_empty_str(&m["ram"]).or_else(|| non_empty_str(&m["memory"])) {
            parts.push(ram.to_owned());
        } else if let Some(gb) = m["ram_gb"].as_u64().or_else(|| m["memory_gb"].as_u64()) {
            parts.push(format!("{gb} GB RAM"));
        }
        if let Some(cpu) = non_empty_str(&m["cpu"]) {
            parts.push(cpu.to_owned());
        }
        if let Some(summary) = non_empty_str(&m["plan_description"]) {
            parts.push(summary.to_owned());
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join(" | "))
    }
}

fn parse_plan(sku: &Value, fallback_name: Option<&str>, fallback_desc: Option<&str>) -> Option<GameServerPlan> {
    let sku_id = non_empty_str(&sku["id"])
        .or_else(|| non_empty_str(&sku["sku_id"]))
        .map(str::to_owned)?;
    let name = non_empty_str(&sku["name"])
        .or(fallback_name)
        .unwrap_or("Plan")
        .to_owned();
    let description = non_empty_str(&sku["summary"])
        .or_else(|| non_empty_str(&sku["description"]))
        .or(fallback_desc)
        .map(str::to_owned);
    let specs = extract_specs(sku);
    let price = extract_price(sku);
    let price_text = price
        .as_ref()
        .map(|(amount, currency)| data::format_minor_amount(*amount, currency));
    Some(GameServerPlan {
        sku_id,
        name,
        description,
        specs,
        price_text,
        amount: price.as_ref().map(|(amount, _)| *amount),
        currency: price.map(|(_, currency)| currency),
    })
}

fn starting_price_of(plans: &[GameServerPlan]) -> Option<String> {
    plans
        .iter()
        .filter_map(|p| Some((p.amount?, p.currency.as_deref()?)))
        .min_by_key(|(amount, _)| *amount)
        .map(|(amount, currency)| data::format_minor_amount(amount, currency))
        .or_else(|| plans.iter().find_map(|p| p.price_text.clone()))
}

fn parse_product_as_game(app_id: &str, product: &Value, fallback_cover: Option<&str>) -> Option<GameServerGame> {
    let id = non_empty_str(&product["id"])
        .or_else(|| non_empty_str(&product["sku_id"]))
        .map(str::to_owned)?;
    let name = non_empty_str(&product["name"])?.to_owned();
    let description = non_empty_str(&product["summary"])
        .or_else(|| non_empty_str(&product["description"]))
        .map(str::to_owned);
    let mut plans = Vec::new();
    for sku in product["skus"].as_array().into_iter().flatten() {
        if let Some(plan) = parse_plan(sku, Some(&name), description.as_deref()) {
            plans.push(plan);
        }
    }
    if plans.is_empty()
        && let Some(plan) = parse_plan(product, Some(&name), description.as_deref())
    {
        plans.push(plan);
    }
    let cover_url = first_asset_url(app_id, product)
        .or_else(|| {
            product["skus"]
                .as_array()
                .and_then(|skus| skus.iter().find_map(|s| first_asset_url(app_id, s)))
        })
        .or_else(|| fallback_cover.map(str::to_owned));
    let starting_price = starting_price_of(&plans);
    Some(GameServerGame {
        id,
        name,
        description,
        cover_url,
        starting_price,
        plans,
    })
}

pub(super) fn parse_catalog(body: &Value) -> Vec<GameServerGame> {
    let collections = body["collections"]
        .as_array()
        .or_else(|| body.as_array())
        .into_iter()
        .flatten();
    let mut out = Vec::new();
    for col in collections {
        let app_id = non_empty_str(&col["application_id"]).unwrap_or(GAME_SERVERS_APP_ID);
        let products = col["products"].as_array();
        if let Some(prods) = products
            && prods.len() > 1
            && prods
                .iter()
                .all(|p| p["skus"].as_array().is_some_and(|skus| skus.len() > 1))
        {
            let col_cover = first_asset_url(app_id, col);
            for prod in prods {
                if let Some(game) = parse_product_as_game(app_id, prod, col_cover.as_deref()) {
                    out.push(game);
                }
            }
            continue;
        }

        let id = non_empty_str(&col["id"])
            .or_else(|| non_empty_str(&col["sku_id"]))
            .map(str::to_owned);
        let name = non_empty_str(&col["name"]).map(str::to_owned);
        if let (Some(id), Some(name)) = (id, name) {
            let description = non_empty_str(&col["summary"])
                .or_else(|| non_empty_str(&col["description"]))
                .map(str::to_owned);
            let mut plans = Vec::new();
            for prod in products.into_iter().flatten() {
                let prod_name = non_empty_str(&prod["name"]);
                let prod_desc = non_empty_str(&prod["summary"])
                    .or_else(|| non_empty_str(&prod["description"]));
                if let Some(skus) = prod["skus"].as_array()
                    && !skus.is_empty()
                {
                    for sku in skus {
                        if let Some(plan) = parse_plan(sku, prod_name, prod_desc) {
                            plans.push(plan);
                        }
                    }
                } else if let Some(plan) = parse_plan(prod, prod_name, prod_desc) {
                    plans.push(plan);
                }
            }
            for sku in col["skus"].as_array().into_iter().flatten() {
                if let Some(plan) = parse_plan(sku, None, description.as_deref()) {
                    plans.push(plan);
                }
            }
            let cover_url = first_asset_url(app_id, col).or_else(|| {
                products.and_then(|prods| prods.iter().find_map(|p| first_asset_url(app_id, p)))
            });
            let starting_price = starting_price_of(&plans);
            out.push(GameServerGame {
                id,
                name,
                description,
                cover_url,
                starting_price,
                plans,
            });
        }
    }
    out
}

pub(super) fn parse_my_servers(body: &Value) -> Vec<UserGameServer> {
    let entries = body["game_servers"]
        .as_array()
        .or_else(|| body["servers"].as_array())
        .or_else(|| body.as_array())
        .into_iter()
        .flatten();
    entries
        .filter_map(|entry| {
            let id = non_empty_str(&entry["id"])
                .or_else(|| non_empty_str(&entry["entitlement_id"]))
                .map(str::to_owned)?;
            let game_name = non_empty_str(&entry["game_name"])
                .or_else(|| non_empty_str(&entry["game"]["name"]))
                .or_else(|| non_empty_str(&entry["application"]["name"]))
                .map(str::to_owned);
            let name = non_empty_str(&entry["name"])
                .map(str::to_owned)
                .or_else(|| game_name.clone())
                .unwrap_or_else(|| "Game Server".to_owned());
            let status = GameServerStatus::parse(
                entry
                    .get("status")
                    .or_else(|| entry.get("state"))
                    .unwrap_or(&Value::Null),
            );
            let host = non_empty_str(&entry["ip"])
                .or_else(|| non_empty_str(&entry["server_ip"]))
                .or_else(|| non_empty_str(&entry["address"]))
                .or_else(|| non_empty_str(&entry["host"]));
            let port = entry["port"]
                .as_u64()
                .map(|p| p.to_string())
                .or_else(|| non_empty_str(&entry["port"]).map(str::to_owned));
            let ip = match (host, port) {
                (Some(h), Some(p)) if !h.contains(':') => Some(format!("{h}:{p}")),
                (Some(h), _) => Some(h.to_owned()),
                (None, _) => non_empty_str(&entry["game_server_panel_url"]).map(str::to_owned),
            };
            let players_online = entry["players_online"]
                .as_u64()
                .or_else(|| entry["player_count"].as_u64());
            let max_players = entry["max_players"]
                .as_u64()
                .or_else(|| entry["player_cap"].as_u64());
            let region = non_empty_str(&entry["region"])
                .or_else(|| non_empty_str(&entry["region_name"]))
                .map(str::to_owned);
            Some(UserGameServer {
                id,
                name,
                game_name,
                status,
                ip,
                players_online,
                max_players,
                region,
            })
        })
        .collect()
}

pub(super) fn parse_regions(body: &Value) -> Vec<String> {
    let entries = body["regions"]
        .as_array()
        .or_else(|| body.as_array())
        .into_iter()
        .flatten();
    entries
        .filter_map(|entry| {
            if let Some(s) = non_empty_str(entry) {
                return Some(s.to_owned());
            }
            if entry["available"].as_bool() == Some(false) {
                return None;
            }
            non_empty_str(&entry["id"])
                .or_else(|| non_empty_str(&entry["name"]))
                .map(str::to_owned)
        })
        .collect()
}

impl Root {
    pub(super) fn shop_game_servers_enter(&mut self) {
        self.shop_request("shop:gameservers:catalog", catalog_route());
        self.shop_request("shop:gameservers:mine", MY_SERVERS_ROUTE.to_owned());
        self.shop_request("shop:gameservers:regions", REGIONS_ROUTE.to_owned());
    }

    pub(super) fn shop_game_servers_refresh(&mut self, cx: &mut Context<Self>) {
        self.shop_forget("shop:gameservers:catalog");
        self.shop_forget("shop:gameservers:mine");
        self.shop_forget("shop:gameservers:regions");
        self.shop_game_servers_enter();
        cx.notify();
    }

    pub(super) fn shop_game_servers_wake(&mut self, id: &str, cx: &mut Context<Self>) {
        if !self.shop.game_servers.waking.insert(id.to_owned()) {
            return;
        }
        let _ = self.requests.send(crate::net::Request::Rest {
            key: Some(format!("shop:gameservers:wake:{id}")),
            method: reqwest::Method::POST,
            route: wake_route(id),
            body: None,
        });
        cx.notify();
    }

    pub(super) fn shop_game_servers_fetched(
        &mut self,
        key: &str,
        body: &Value,
        cx: &mut Context<Self>,
    ) -> bool {
        if let Some(id) = key.strip_prefix("shop:gameservers:wake:") {
            self.shop.game_servers.waking.remove(id);
            if body["ok"] == true {
                self.shop_forget("shop:gameservers:mine");
                self.shop_request("shop:gameservers:mine", MY_SERVERS_ROUTE.to_owned());
                self.show_success_toast("Waking up server...".to_owned(), cx);
            } else {
                let msg = body["body"]["message"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .unwrap_or("Unable to wake game server.")
                    .to_owned();
                self.put_app_toast(msg, false, cx);
            }
            cx.notify();
            return true;
        }
        match key {
            "shop:gameservers:catalog" => {
                self.shop.game_servers.catalog_loaded = true;
                if body["fetch_failed"] == true {
                    self.shop_forget(key);
                } else {
                    self.shop.game_servers.catalog = parse_catalog(body);
                }
                true
            }
            "shop:gameservers:mine" => {
                self.shop.game_servers.my_servers_loaded = true;
                if body["fetch_failed"] == true {
                    self.shop_forget(key);
                } else {
                    self.shop.game_servers.my_servers = parse_my_servers(body);
                }
                true
            }
            "shop:gameservers:regions" => {
                self.shop.game_servers.regions_loaded = true;
                if body["fetch_failed"] == true {
                    self.shop_forget(key);
                } else {
                    self.shop.game_servers.regions = parse_regions(body);
                }
                true
            }
            _ => false,
        }
    }

    pub(super) fn shop_game_servers(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let state_loaded = self.shop.game_servers.catalog_loaded;
        let regions_unavailable =
            self.shop.game_servers.regions_loaded && self.shop.game_servers.regions.is_empty();
        let my_servers = self.shop.game_servers.my_servers.clone();
        let catalog = self.shop.game_servers.catalog.clone();
        let waking = self.shop.game_servers.waking.clone();

        let my_section = if !my_servers.is_empty() {
            let cards: Vec<AnyElement> = my_servers
                .into_iter()
                .map(|server| {
                    let server_id = server.id.clone();
                    let status_label = server.status.label();
                    let dot_rgb = server.status.dot_rgb();
                    let can_wake = server.status.can_wake();
                    let is_waking = waking.contains(&server_id);
                    let players = server.players_online.map(|online| match server.max_players {
                        Some(max) => format!("{online}/{max}"),
                        None => online.to_string(),
                    });
                    let ip_for_copy = server.ip.clone();
                    div()
                        .id(SharedString::from(format!("gs-mine-{server_id}")))
                        .p(px(16.))
                        .rounded(px(12.))
                        .bg(color("--background-surface-high"))
                        .border_1()
                        .border_color(color("--border-subtle"))
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap(px(16.))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(6.))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(10.))
                                        .child(
                                            text(16., 20., 600., "--text-strong")
                                                .child(server.name),
                                        )
                                        .when_some(server.game_name, |row, game_name| {
                                            row.child(
                                                text(13., 18., 500., "--text-muted")
                                                    .child(game_name),
                                            )
                                        })
                                        .child(
                                            div()
                                                .px(px(8.))
                                                .py(px(2.))
                                                .rounded(px(10.))
                                                .bg(color("--background-mod-subtle"))
                                                .flex()
                                                .items_center()
                                                .gap(px(6.))
                                                .child(
                                                    div()
                                                        .size(px(8.))
                                                        .rounded_full()
                                                        .bg(rgba(dot_rgb)),
                                                )
                                                .child(
                                                    text(12., 16., 600., "--text-default")
                                                        .child(format!(
                                                            "{}: {status_label}",
                                                            dc_intl::t("n+ZX7y")
                                                        )),
                                                ),
                                        ),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .flex_wrap()
                                        .items_center()
                                        .gap(px(12.))
                                        .when_some(players, |row, count| {
                                            row.child(
                                                text(13., 18., 400., "--text-muted").child(
                                                    format!("{}: {count}", dc_intl::t("bDdi7n")),
                                                ),
                                            )
                                        })
                                        .when_some(server.region, |row, region| {
                                            row.child(
                                                text(13., 18., 400., "--text-muted").child(region),
                                            )
                                        })
                                        .when_some(ip_for_copy, |row, ip| {
                                            let ip_copy = ip.clone();
                                            row.child(
                                                div()
                                                    .id(SharedString::from(format!(
                                                        "gs-copy-{server_id}"
                                                    )))
                                                    .px(px(8.))
                                                    .py(px(3.))
                                                    .rounded(px(6.))
                                                    .bg(color("--background-mod-subtle"))
                                                    .cursor_pointer()
                                                    .hover(|b| b.bg(color("--background-mod-strong")))
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        cx.write_to_clipboard(
                                                            ClipboardItem::new_string(
                                                                ip_copy.clone(),
                                                            ),
                                                        );
                                                        this.show_success_toast(
                                                            dc_intl::t("L/PwZf").to_owned(),
                                                            cx,
                                                        );
                                                    }))
                                                    .child(
                                                        text(13., 18., 500., "--text-default")
                                                            .child(format!(
                                                                "{}: {ip}",
                                                                dc_intl::t("7phwMG")
                                                            )),
                                                    ),
                                            )
                                        }),
                                ),
                        )
                        .when(can_wake, |card| {
                            let wake_id = server_id.clone();
                            card.child(
                                div()
                                    .id(SharedString::from(format!("gs-wake-{wake_id}")))
                                    .h(px(34.))
                                    .px(px(14.))
                                    .rounded(px(8.))
                                    .bg(color("--control-primary-background-default"))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .when(!is_waking, |btn| {
                                        btn.cursor_pointer().on_click(cx.listener(
                                            move |this, _, _, cx| {
                                                this.shop_game_servers_wake(&wake_id, cx);
                                            },
                                        ))
                                    })
                                    .child(text(14., 18., 600., "--white").child(
                                        if is_waking {
                                            "Starting...".to_owned()
                                        } else {
                                            dc_intl::t("TMzy7d").to_owned()
                                        },
                                    )),
                            )
                        })
                        .into_any_element()
                })
                .collect();
            Some(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .child(text(18., 22., 700., "--text-strong").child(dc_intl::t("BOWmmT")))
                    .children(cards)
                    .into_any_element(),
            )
        } else {
            None
        };

        let catalog_cards: Vec<AnyElement> = catalog
            .into_iter()
            .map(|game| {
                let game_id = game.id.clone();
                let art = game
                    .cover_url
                    .as_deref()
                    .and_then(|url| self.shop_img_box(url, 320., 160.));
                let plans_count = game.plans.len();
                let price_line = match (&game.starting_price, plans_count) {
                    (Some(price), n) if n > 1 => format!("From {price} | {n} plans"),
                    (Some(price), _) => format!("From {price}"),
                    (None, n) if n > 0 => format!("{n} plan(s) available"),
                    (None, _) => "Dedicated hosted server plans".to_owned(),
                };
                div()
                    .id(SharedString::from(format!("gs-card-{game_id}")))
                    .w(px(320.))
                    .rounded(px(12.))
                    .bg(color("--background-surface-high"))
                    .border_1()
                    .border_color(color("--border-subtle"))
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .w_full()
                            .h(px(160.))
                            .bg(color("--background-base-low"))
                            .overflow_hidden()
                            .flex()
                            .items_center()
                            .justify_center()
                            .when_some(art, |box_, image| {
                                box_.child(img(image).size_full().object_fit(gpui::ObjectFit::Cover))
                            })
                            .when(game.cover_url.is_none(), |box_| {
                                box_.child(text(16., 20., 600., "--text-muted").child(game.name.clone()))
                            }),
                    )
                    .child(
                        div()
                            .p(px(16.))
                            .flex_1()
                            .flex()
                            .flex_col()
                            .justify_between()
                            .gap(px(12.))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(4.))
                                    .child(text(16., 20., 700., "--text-strong").child(game.name))
                                    .when_some(game.description, |col, desc| {
                                        col.child(text(13., 18., 400., "--text-default").child(desc))
                                    })
                                    .child(text(13., 18., 500., "--text-muted").child(price_line)),
                            )
                            .child(
                                div()
                                    .id(SharedString::from(format!("gs-plans-{game_id}")))
                                    .h(px(36.))
                                    .rounded(px(8.))
                                    .bg(color("--control-primary-background-default"))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .hover(|b| b.bg(color("--background-brand")))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.shop.game_servers.plans_modal_game_id =
                                            Some(game_id.clone());
                                        cx.notify();
                                    }))
                                    .child(
                                        text(14., 18., 600., "--white")
                                            .child(dc_intl::t("NurDjc")),
                                    ),
                            ),
                    )
                    .into_any_element()
            })
            .collect();

        let catalog_section = if !catalog_cards.is_empty() {
            div()
                .flex()
                .flex_wrap()
                .gap(px(16.))
                .children(catalog_cards)
                .into_any_element()
        } else {
            div()
                .p(px(28.))
                .rounded(px(12.))
                .bg(color("--background-surface-high"))
                .border_1()
                .border_color(color("--border-subtle"))
                .flex()
                .flex_col()
                .items_center()
                .gap(px(10.))
                .child(text(16., 20., 600., "--text-strong").child(if state_loaded {
                    "No Game Servers available right now."
                } else {
                    "Loading Game Servers..."
                }))
                .when(state_loaded, |box_| {
                    box_.child(
                        div()
                            .id("gs-retry")
                            .h(px(34.))
                            .px(px(14.))
                            .rounded(px(8.))
                            .bg(color("--background-mod-subtle"))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(|b| b.bg(color("--background-mod-strong")))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.shop_game_servers_refresh(cx);
                            }))
                            .child(text(14., 18., 500., "--text-strong").child("Refresh")),
                    )
                })
                .into_any_element()
        };

        div()
            .w_full()
            .p(px(32.))
            .flex()
            .justify_center()
            .child(
                div()
                    .w_full()
                    .max_w(px(1040.))
                    .flex()
                    .flex_col()
                    .gap(px(24.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(12.))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(4.))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(8.))
                                            .child(
                                                text(24., 30., 700., "--text-strong")
                                                    .child(dc_intl::t("vCzwM7")),
                                            )
                                            .child(beta_badge()),
                                    )
                                    .child(text(14., 20., 400., "--text-muted").child(
                                        "Spin up dedicated game servers hosted in Discord.",
                                    )),
                            )
                            .child(
                                div()
                                    .id("gs-refresh-top")
                                    .h(px(32.))
                                    .px(px(12.))
                                    .rounded(px(8.))
                                    .bg(color("--background-mod-subtle"))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .hover(|b| b.bg(color("--background-mod-strong")))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.shop_game_servers_refresh(cx);
                                    }))
                                    .child(text(13., 16., 500., "--text-default").child("Refresh")),
                            ),
                    )
                    .when(regions_unavailable, |col| {
                        col.child(
                            div()
                                .px(px(14.))
                                .py(px(10.))
                                .rounded(px(8.))
                                .bg(color("--background-mod-subtle"))
                                .child(
                                    text(13., 18., 500., "--text-default")
                                        .child(dc_intl::t("J6e/HU")),
                                ),
                        )
                    })
                    .children(my_section)
                    .child(catalog_section),
            )
            .into_any_element()
    }

    pub(in crate::ui) fn shop_game_servers_modal_layer(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let game_id = self.shop.game_servers.plans_modal_game_id.as_ref()?;
        let game = self
            .shop
            .game_servers
            .catalog
            .iter()
            .find(|g| &g.id == game_id)?
            .clone();

        let plan_rows: Vec<AnyElement> = if game.plans.is_empty() {
            vec![
                div()
                    .p(px(16.))
                    .rounded(px(8.))
                    .bg(color("--background-base-low"))
                    .child(
                        text(14., 20., 400., "--text-muted")
                            .child("Plan details are unavailable right now."),
                    )
                    .into_any_element(),
            ]
        } else {
            game.plans
                .iter()
                .enumerate()
                .map(|(index, plan)| {
                    let price_str = plan.price_text.clone().unwrap_or_default();
                    let plan_name = plan.name.clone();
                    div()
                        .id(SharedString::from(format!("gs-plan-row-{index}")))
                        .p(px(14.))
                        .rounded(px(8.))
                        .bg(color("--background-base-low"))
                        .border_1()
                        .border_color(color("--border-subtle"))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(12.))
                        .child(
                            div()
                                .flex_1()
                                .flex()
                                .flex_col()
                                .gap(px(3.))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(8.))
                                        .child(
                                            text(15., 20., 600., "--text-strong").child(plan_name),
                                        )
                                        .when(!price_str.is_empty(), |row| {
                                            row.child(
                                                text(13., 18., 600., "--text-brand")
                                                    .child(price_str),
                                            )
                                        }),
                                )
                                .when_some(plan.specs.clone(), |col, specs| {
                                    col.child(text(12., 16., 500., "--text-muted").child(specs))
                                })
                                .when_some(plan.description.clone(), |col, desc| {
                                    col.child(text(13., 18., 400., "--text-default").child(desc))
                                }),
                        )
                        .into_any_element()
                })
                .collect()
        };

        Some(
            deferred(
                div()
                    .id("gs-plans-backdrop")
                    .occlude()
                    .absolute()
                    .inset_0()
                    .bg(rgba(0x000000b8))
                    .flex()
                    .items_center()
                    .justify_center()
                    .p(px(24.))
                    .on_mouse_down(
                        gpui::MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.shop.game_servers.plans_modal_game_id = None;
                            cx.notify();
                        }),
                    )
                    .child(
                        div()
                            .id("gs-plans-modal")
                            .w(px(520.))
                            .max_h(px(620.))
                            .rounded(px(12.))
                            .bg(color("--background-surface-high"))
                            .border_1()
                            .border_color(color("--border-subtle"))
                            .p(px(20.))
                            .flex()
                            .flex_col()
                            .gap(px(16.))
                            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| {
                                cx.stop_propagation();
                            })
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(12.))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(8.))
                                            .child(
                                                text(18., 22., 700., "--text-strong")
                                                    .child(format!(
                                                        "{} - {}",
                                                        game.name,
                                                        dc_intl::t("NurDjc")
                                                    )),
                                            )
                                            .child(beta_badge()),
                                    )
                                    .child(
                                        div()
                                            .id("gs-plans-close")
                                            .size(px(28.))
                                            .rounded(px(6.))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .cursor_pointer()
                                            .hover(|b| b.bg(color("--background-mod-subtle")))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.shop.game_servers.plans_modal_game_id = None;
                                                cx.notify();
                                            }))
                                            .child(icon("modal_close", 16., "--text-default")),
                                    ),
                            )
                            .when_some(game.description, |col, desc| {
                                col.child(text(13., 18., 400., "--text-muted").child(desc))
                            })
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(10.))
                                    .children(plan_rows),
                            )
                            .child(
                                div()
                                    .flex()
                                    .justify_end()
                                    .child(
                                        div()
                                            .id("gs-plans-done")
                                            .h(px(34.))
                                            .px(px(16.))
                                            .rounded(px(8.))
                                            .bg(color("--background-mod-subtle"))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .cursor_pointer()
                                            .hover(|b| b.bg(color("--background-mod-strong")))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.shop.game_servers.plans_modal_game_id = None;
                                                cx.notify();
                                            }))
                                            .child(
                                                text(14., 18., 500., "--text-strong")
                                                    .font_weight(FontWeight(500.))
                                                    .child(dc_intl::t("4gTnU0")),
                                            ),
                                    ),
                            ),
                    ),
            )
            .with_priority(2)
            .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn catalog_route_and_wake_route_match_discord_endpoints() {
        let route = catalog_route();
        assert!(route.contains("/storefront/collections/applications?"));
        assert!(route.contains("application_id=1340102344645283891"));
        assert!(route.contains("sku_types=5&sku_types=6"));
        assert!(route.contains("include_pricing=true"));
        assert_eq!(wake_route("gs-123"), "/users/@me/game-servers/gs-123/wake");
    }

    #[test]
    fn parse_catalog_handles_collections_with_skus_and_multi_product_collections() {
        let single_per_collection = json!({
            "collections": [{
                "id": "col-1",
                "application_id": "1340102344645283891",
                "name": "Minecraft",
                "summary": "Survive and build together.",
                "banner_asset": "mc_banner",
                "products": [{
                    "id": "prod-1",
                    "name": "Minecraft Tiers",
                    "skus": [
                        {
                            "id": "sku-basic",
                            "name": "Starter",
                            "price": {"amount": 499, "currency": "usd"},
                            "tenant_metadata": {"game_server": {"max_players": 8, "ram_gb": 4}}
                        },
                        {
                            "id": "sku-pro",
                            "name": "Pro",
                            "prices": {"0": {"country_prices": {"prices": [{"amount": 999, "currency": "usd"}]}}}
                        }
                    ]
                }]
            }]
        });
        let games = parse_catalog(&single_per_collection);
        assert_eq!(games.len(), 1);
        assert_eq!(games[0].name, "Minecraft");
        assert_eq!(games[0].plans.len(), 2);
        assert_eq!(games[0].starting_price.as_deref(), Some("USD 4.99"));
        assert_eq!(games[0].plans[0].specs.as_deref(), Some("8 players | 4 GB RAM"));
        assert_eq!(games[0].plans[1].price_text.as_deref(), Some("USD 9.99"));

        let multi_product_collection = json!({
            "collections": [{
                "id": "bucket",
                "name": "Featured",
                "products": [
                    {
                        "id": "g1",
                        "name": "Palworld",
                        "skus": [
                            {"id": "s1", "name": "Small", "price": {"amount": 799, "currency": "usd"}},
                            {"id": "s2", "name": "Large", "price": {"amount": 1599, "currency": "usd"}}
                        ]
                    },
                    {
                        "id": "g2",
                        "name": "Terraria",
                        "skus": [
                            {"id": "s3", "name": "Small", "price": {"amount": 299, "currency": "usd"}},
                            {"id": "s4", "name": "Large", "price": {"amount": 599, "currency": "usd"}}
                        ]
                    }
                ]
            }]
        });
        let expanded = parse_catalog(&multi_product_collection);
        assert_eq!(expanded.len(), 2);
        assert_eq!(expanded[0].name, "Palworld");
        assert_eq!(expanded[1].name, "Terraria");
        assert_eq!(expanded[1].starting_price.as_deref(), Some("USD 2.99"));
    }

    #[test]
    fn parse_my_servers_regions_and_status_wake_flags() {
        let body = json!({
            "game_servers": [
                {
                    "id": "srv-1",
                    "name": "SMP World",
                    "game_name": "Minecraft",
                    "status": "SLEEPING",
                    "ip": "203.0.113.10",
                    "port": 25565,
                    "players_online": 0,
                    "max_players": 10,
                    "region": "eu-central"
                },
                {
                    "id": "srv-2",
                    "name": "Pal Server",
                    "status": 1,
                    "address": "203.0.113.20:8211",
                    "player_count": 4
                }
            ]
        });
        let servers = parse_my_servers(&body);
        assert_eq!(servers.len(), 2);
        assert_eq!(servers[0].status, GameServerStatus::Sleeping);
        assert!(servers[0].status.can_wake());
        assert_eq!(servers[0].ip.as_deref(), Some("203.0.113.10:25565"));
        assert_eq!(servers[1].status, GameServerStatus::Online);
        assert!(!servers[1].status.can_wake());
        assert_eq!(servers[1].ip.as_deref(), Some("203.0.113.20:8211"));

        let regions = parse_regions(&json!({
            "regions": [
                {"id": "us-east", "available": true},
                {"id": "ap-south", "available": false}
            ]
        }));
        assert_eq!(regions, vec!["us-east"]);
    }
}
