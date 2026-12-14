//! The time-limited collection promotions of the Shop home: a collection sale or a sequenced offer (the "Daily
//! deals" calendar) drawn over the hero. Everything here is server data: `GET /storefront/promotions` (module 828596,
//! records of module 65238) names the promotion, its end and its countdown style, and
//! `GET /collectibles-collection-sequenced-offers` (`eh` of module 969935) lists the calendar's days and their art.
//! Which day is open is the position of the live sequenced-offer promotion (module 654512); revealing it is local
//! only (`COLLECTIBLES_SEQUENCED_OFFER_REVEAL`, persisted by `CollectiblesSequencedOfferRevealStore` of module
//! 579720), with no request.

use chrono::{DateTime, Datelike, TimeZone};
use serde_json::Value;

/// `GET /storefront/promotions` for the collectibles storefront (`rd([FYj])` of module 828596).
pub fn promotions_route() -> String {
    format!(
        "/storefront/promotions?application_ids={}",
        super::data::APPLICATION_ID
    )
}

/// `COLLECTIBLES_COLLECTION_SEQUENCED_OFFERS` (module 652215).
pub const SEQUENCED_OFFERS_ROUTE: &str = "/collectibles-collection-sequenced-offers";

/// The experiment the calendar carousel waits on (module 195271, variation 1 enables it).
pub const CAROUSEL_EXPERIMENT: &str = "2026-10-shop-twelve-days-promo";

/// The persisted reveal store (`persistKey` of module 579720) and its one field.
pub const REVEAL_STORE_KEY: &str = "CollectiblesSequencedOfferRevealStore";

const DAY_MS: i64 = 86_400_000;

/// `discount.type` `PERCENT` (`RP` of module 288106).
const DISCOUNT_PERCENT: i64 = 2;

/// `countdown_style` (module 665414); a sequenced offer without one is dark, a sale without one draws dark too.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CountdownStyle {
    Light,
    #[default]
    Dark,
    GradientV1,
    Transparent,
}

impl CountdownStyle {
    fn parse(value: &Value) -> Self {
        match value.as_str() {
            Some("LIGHT") => Self::Light,
            Some("GRADIENT_V1") => Self::GradientV1,
            Some("TRANSPARENT") => Self::Transparent,
            _ => Self::Dark,
        }
    }
}

/// `tenant_metadata.collectibles` of a promotion, for the two kinds the hero draws.
#[derive(Clone, Debug, PartialEq)]
pub enum Collectibles {
    Sale {
        collection_id: String,
        style: CountdownStyle,
        show_cta: bool,
        left: bool,
    },
    Sequenced {
        collection_id: String,
        position: i64,
        style: CountdownStyle,
        show_cta: bool,
        left: bool,
    },
    Other,
}

/// A storefront promotion (module 65238's record), the fields the Shop home reads.
#[derive(Clone, Debug, PartialEq)]
pub struct Promotion {
    pub id: String,
    pub application_id: String,
    pub sku_ids: Option<Vec<String>>,
    pub starts_at: Option<i64>,
    pub ends_at: Option<i64>,
    pub reward_status: Option<i64>,
    /// `reward_config.discount`: its type, amount and `fiat_enabled`.
    pub discount: Option<(i64, i64, bool)>,
    pub collectibles: Option<Collectibles>,
    /// `navigation.tab` of a sale or a sequenced offer, `shared.navigation.tab` of a collect-and-claim.
    pub nav_tab: Option<NavTab>,
    /// `tenant_metadata.collectibles.type` is `TARGETED_OFFER` (`Dj` of module 518865).
    pub targeted_offer: bool,
}

/// A promotion's own header tab: its title, an icon name (`TAG`, `NITRO` or `ORBS`, module 805974) and its collection.
#[derive(Clone, Debug, PartialEq)]
pub struct NavTab {
    pub title: String,
    pub icon: Option<String>,
    pub collection_id: String,
    collect_and_claim: bool,
}

/// One day of the calendar (`en` of module 969935).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Day {
    pub position: i64,
    pub card_shape: String,
    pub locked: Option<String>,
    pub hint: Option<String>,
    pub idle_animation: Option<String>,
    pub reveal_animation: Option<String>,
}

/// `COLLECTIBLES_SEQUENCED_OFFERS_FETCH_SUCCESS`'s record.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SequencedOffers {
    pub collection_id: Option<String>,
    pub starts_at: Option<i64>,
    pub ends_at: Option<i64>,
    pub days: Vec<Day>,
    pub help_center_article_id: Option<String>,
}

/// Milliseconds since the epoch of an ISO 8601 time.
pub fn parse_time(value: &Value) -> Option<i64> {
    DateTime::parse_from_rfc3339(value.as_str()?)
        .ok()
        .map(|time| time.timestamp_millis())
}

fn text(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        _ => None,
    }
}

fn parse_collectibles(value: &Value) -> Option<Collectibles> {
    if value.is_null() {
        return None;
    }
    // `countdown_position` defaults to RIGHT and `show_countdown_cta` to true (module 65238).
    let left = value["countdown_position"].as_str() == Some("LEFT");
    let show_cta = value["show_countdown_cta"].as_bool().unwrap_or(true);
    let collection_id = text(&value["collection_id"]).unwrap_or_default();
    Some(match value["type"].as_str() {
        Some("COLLECTION_SALE") => Collectibles::Sale {
            collection_id,
            style: CountdownStyle::parse(&value["countdown_style"]),
            show_cta,
            left,
        },
        Some("COLLECTION_SEQUENCED_OFFER") => Collectibles::Sequenced {
            collection_id,
            position: value["position"].as_i64().unwrap_or(0),
            style: CountdownStyle::parse(&value["countdown_style"]),
            show_cta,
            left,
        },
        _ => Collectibles::Other,
    })
}

/// `Ay.createFromServer` of module 65238, for one entry of `promotions`.
pub fn parse_promotion(value: &Value) -> Option<Promotion> {
    let discount = &value["reward_config"]["discount"];
    Some(Promotion {
        id: text(&value["id"])?,
        application_id: text(&value["application_id"]).unwrap_or_default(),
        sku_ids: value["sku_ids"]
            .as_array()
            .map(|list| list.iter().filter_map(text).collect()),
        starts_at: parse_time(&value["starts_at"]),
        ends_at: parse_time(&value["ends_at"]),
        reward_status: value["reward_status"].as_i64(),
        discount: (!discount.is_null()).then(|| {
            (
                discount["type"].as_i64().unwrap_or(0),
                discount["amount"].as_i64().unwrap_or(0),
                discount["fiat_enabled"].as_bool().unwrap_or(false),
            )
        }),
        collectibles: parse_collectibles(&value["tenant_metadata"]["collectibles"]),
        nav_tab: parse_nav_tab(&value["tenant_metadata"]["collectibles"]),
        targeted_offer: value["tenant_metadata"]["collectibles"]["type"].as_str()
            == Some("TARGETED_OFFER"),
    })
}

fn parse_nav_tab(value: &Value) -> Option<NavTab> {
    let collect_and_claim = match value["type"].as_str()? {
        "COLLECTION_SALE" | "COLLECTION_SEQUENCED_OFFER" => false,
        "COLLECT_AND_CLAIM" => true,
        _ => return None,
    };
    let navigation = if collect_and_claim {
        &value["shared"]["navigation"]
    } else {
        &value["navigation"]
    };
    let tab = &navigation["tab"];
    Some(NavTab {
        title: tab["title"].as_str()?.to_owned(),
        icon: tab["icon"].as_str().map(str::to_owned),
        collection_id: text(&value["collection_id"])?,
        collect_and_claim,
    })
}

/// `rewardStatus` `EARNED` (`GM` of module 288106).
const REWARD_EARNED: i64 = 1;

/// `HH` of module 758461: the storefront's first promotion is a targeted offer whose reward was earned. Browse then
/// lists "Offer Eligible".
pub fn offer_eligible(promotions: &[Promotion]) -> bool {
    promotions
        .first()
        .is_some_and(|first| first.targeted_offer && first.reward_status == Some(REWARD_EARNED))
}

/// `rewardStatus` `CONSUMED` (`GM` of module 288106).
const REWARD_CONSUMED: i64 = 4;

/// The promotion tab at the end of the header (`T` of `useCollectiblesShopNavigationMenuOptions`, module 513513): from
/// the storefront's first promotion, a collect-and-claim tab unless its reward is used up, else a sale's or a sequenced
/// offer's.
pub fn nav_tab(promotions: &[Promotion]) -> Option<&NavTab> {
    let first = promotions.first()?;
    let tab = first.nav_tab.as_ref()?;
    if tab.collect_and_claim && first.reward_status == Some(REWARD_CONSUMED) {
        return None;
    }
    Some(tab)
}

/// `{promotions: [...]}` of `GET /storefront/promotions`.
pub fn parse_promotions(body: &Value) -> Vec<Promotion> {
    body["promotions"]
        .as_array()
        .map(|list| list.iter().filter_map(parse_promotion).collect())
        .unwrap_or_default()
}

/// The answer of `GET /collectibles-collection-sequenced-offers` (`eh` and `en` of module 969935).
pub fn parse_sequenced_offers(body: &Value) -> Option<SequencedOffers> {
    let list = body["promotions"].as_array()?;
    Some(SequencedOffers {
        collection_id: text(&body["collection_id"]),
        starts_at: parse_time(&body["starts_at"]),
        ends_at: parse_time(&body["ends_at"]),
        days: list
            .iter()
            .map(|day| {
                let assets = &day["assets"];
                let url = |key: &str| assets[key].as_str().map(str::to_owned);
                Day {
                    position: day["position"].as_i64().unwrap_or(0),
                    card_shape: day["card_shape"].as_str().unwrap_or_default().to_owned(),
                    locked: url("locked"),
                    hint: url("hint"),
                    idle_animation: url("idle_animation"),
                    reveal_animation: url("reveal_animation"),
                }
            })
            .collect(),
        help_center_article_id: text(&body["help_center_article_id"]),
    })
}

/// `us` of module 181170: started (or no start) and not yet ended.
pub fn is_live(promotion: &Promotion, now: i64) -> bool {
    promotion.starts_at.is_none_or(|start| start <= now)
        && promotion.ends_at.is_none_or(|end| end > now)
}

/// `G` of module 248180: the percentage of a fiat-enabled percent discount.
fn percent_off(promotion: &Promotion) -> Option<i64> {
    match promotion.discount {
        Some((DISCOUNT_PERCENT, amount, true)) => Some(amount),
        _ => None,
    }
}

/// What the hero's countdown banner shows (`rX`/`Nc` of module 568631).
#[derive(Clone, Debug, PartialEq)]
pub struct HeroPromotion {
    /// `Some(percent)` for a collection sale, `None` for a sequenced offer.
    pub percent_off: Option<i64>,
    pub ends_at: i64,
    pub style: CountdownStyle,
    pub show_cta: bool,
    pub left: bool,
}

/// The countdown of a collection's hero (module 643306): only the application's first promotion is looked at
/// (module 223311); a live sale with a positive percentage wins, else a live sequenced offer with an end.
pub fn hero_promotion(
    promotions: &[Promotion],
    collection: &str,
    now: i64,
) -> Option<HeroPromotion> {
    let first = promotions.first()?;
    let ends_at = first.ends_at?;
    if !is_live(first, now) {
        return None;
    }
    match first.collectibles.as_ref()? {
        Collectibles::Sale {
            collection_id,
            style,
            show_cta,
            left,
        } if collection_id == collection => {
            let percent = percent_off(first).filter(|percent| *percent > 0)?;
            Some(HeroPromotion {
                percent_off: Some(percent),
                ends_at,
                style: *style,
                show_cta: *show_cta,
                left: *left,
            })
        }
        Collectibles::Sequenced {
            collection_id,
            style,
            show_cta,
            left,
            ..
        } if collection_id == collection => Some(HeroPromotion {
            percent_off: None,
            ends_at,
            style: *style,
            show_cta: *show_cta,
            left: *left,
        }),
        _ => None,
    }
}

/// The open day (module 654512 over `bY` of module 669470): the position of the first live sequenced-offer
/// promotion of the collection.
pub fn open_position(promotions: &[Promotion], collection: &str, now: i64) -> Option<i64> {
    promotions
        .iter()
        .find_map(|promotion| match &promotion.collectibles {
            Some(Collectibles::Sequenced {
                collection_id,
                position,
                ..
            }) if collection_id == collection && is_live(promotion, now) => Some(*position),
            _ => None,
        })
}

/// Module 695960: the calendar shows while it has days and has not ended (`YB` of module 198329: with no end it
/// lasts as long as a day is open).
pub fn calendar_live(offers: &SequencedOffers, has_open: bool, now: i64) -> bool {
    !offers.days.is_empty()
        && match offers.ends_at {
            Some(end) => end > now,
            None => has_open,
        }
}

/// The states of a day (`k$` of module 198329).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DayState {
    Locked,
    Openable,
    Hint,
    Revealed,
}

/// `d` of module 198329: the first position after the open one (after 0 when none is open).
pub fn hint_position(positions: &[i64], open: Option<i64>) -> Option<i64> {
    let after = open.unwrap_or(0);
    positions.iter().copied().filter(|p| *p > after).min()
}

/// `q9` of module 198329.
pub fn day_state(position: i64, open: Option<i64>, hint: Option<i64>, revealed: bool) -> DayState {
    if Some(position) == hint {
        return DayState::Hint;
    }
    match open {
        None => DayState::Locked,
        Some(open) if position < open => DayState::Revealed,
        Some(open) if position == open => {
            if revealed {
                DayState::Revealed
            } else {
                DayState::Openable
            }
        }
        Some(_) => DayState::Locked,
    }
}

/// `KH` of module 198329: a day unlocks `position - 1` days after the calendar starts.
pub fn reveal_date(starts_at: Option<i64>, position: i64) -> Option<i64> {
    starts_at.map(|start| start + (position - 1) * DAY_MS)
}

const MONTHS: [(&str, &str); 12] = [
    ("Jan", "January"),
    ("Feb", "February"),
    ("Mar", "March"),
    ("Apr", "April"),
    ("May", "May"),
    ("Jun", "June"),
    ("Jul", "July"),
    ("Aug", "August"),
    ("Sep", "September"),
    ("Oct", "October"),
    ("Nov", "November"),
    ("Dec", "December"),
];

/// `Hm` of module 198329 in English: `{month: "short", day: "numeric"}`, the short month given a period unless it is
/// the whole month name ("Dec. 5", "May 5"), in the zone `zone` (the client's own).
pub fn reveal_date_label<Tz: TimeZone>(at: i64, zone: &Tz) -> Option<String> {
    let date = zone.timestamp_millis_opt(at).single()?;
    let (short, long) = MONTHS[date.month0() as usize];
    let month = if short == long {
        short.to_owned()
    } else {
        format!("{short}.")
    };
    Some(format!("{month} {}", date.day()))
}

/// `Tf` of module 5377: whole days, hours, minutes and seconds from `now` to `end`; all zero once it is reached.
pub fn countdown(now: i64, end: i64) -> [i64; 4] {
    if now > end {
        return [0; 4];
    }
    let mut left = end - now;
    let mut out = [0; 4];
    for (slot, unit) in out.iter_mut().zip([DAY_MS, 3_600_000, 60_000, 1_000]) {
        *slot = left / unit;
        left -= *slot * unit;
    }
    out
}

/// `z0` of module 568631: the digit groups, two digits each, with the days only while there are any.
pub fn countdown_groups(parts: [i64; 4]) -> Vec<String> {
    let [days, hours, minutes, seconds] = parts;
    let shown: &[i64] = if days > 0 {
        &[days, hours, minutes, seconds]
    } else {
        &[hours, minutes, seconds]
    };
    shown.iter().map(|value| format!("{value:02}")).collect()
}

/// `lF` of module 568631.
pub fn countdown_done(parts: [i64; 4]) -> bool {
    parts == [0; 4]
}

/// `CollectiblesSequencedOfferRevealStore` (module 579720): `userId:collectionId:position` of the days revealed.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Reveals(pub Vec<String>);

impl Reveals {
    fn key(user: &str, collection: &str, position: i64) -> String {
        format!("{user}:{collection}:{position}")
    }

    /// `initialize` from the persisted `{revealedDayKeys}`.
    pub fn from_persisted(value: Option<&Value>) -> Self {
        Self(
            value
                .and_then(|value| value["revealedDayKeys"].as_array())
                .map(|list| {
                    list.iter()
                        .filter_map(|key| key.as_str().map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default(),
        )
    }

    pub fn to_persisted(&self) -> Value {
        serde_json::json!({ "revealedDayKeys": self.0 })
    }

    pub fn is_revealed(&self, user: &str, collection: &str, position: i64) -> bool {
        self.0.contains(&Self::key(user, collection, position))
    }

    /// `COLLECTIBLES_SEQUENCED_OFFER_REVEAL`: keeps this user's keys for the collection and adds the day. Returns
    /// whether anything changed.
    pub fn reveal(&mut self, user: &str, collection: &str, position: i64) -> bool {
        let key = Self::key(user, collection, position);
        if self.0.contains(&key) {
            return false;
        }
        let prefix = format!("{user}:{collection}:");
        self.0.retain(|kept| kept.starts_with(&prefix));
        self.0.push(key);
        true
    }
}

/// One tile of the carousel (module 579720's `tileProps`), in position order.
#[derive(Clone, Debug, PartialEq)]
pub struct Tile {
    pub day: i64,
    pub state: DayState,
    /// The collection's product for the day (`products[position - 1]`).
    pub sku: Option<String>,
    pub large_square: bool,
    pub locked: Option<String>,
    pub hint: Option<String>,
    pub idle_animation: Option<String>,
    pub reveal_animation: Option<String>,
    pub reveal_date: Option<i64>,
}

/// Module 579720 on the home surface: the days sorted by position, each with its state and product. Every shape but
/// `LARGE_SQUARE` is drawn as a small square there.
pub fn tiles(
    offers: &SequencedOffers,
    products: &[String],
    open: Option<i64>,
    open_revealed: bool,
) -> Vec<Tile> {
    let positions: Vec<i64> = offers.days.iter().map(|day| day.position).collect();
    let hint = hint_position(&positions, open);
    let mut days = offers.days.clone();
    days.sort_by_key(|day| day.position);
    days.into_iter()
        .map(|day| Tile {
            day: day.position,
            state: day_state(day.position, open, hint, open_revealed),
            sku: usize::try_from(day.position - 1)
                .ok()
                .and_then(|index| products.get(index).cloned()),
            large_square: day.card_shape == "LARGE_SQUARE",
            locked: day.locked,
            hint: day.hint,
            idle_animation: day.idle_animation,
            reveal_animation: day.reveal_animation,
            reveal_date: reveal_date(offers.starts_at, day.position),
        })
        .collect()
}

/// `initialScrollIndex` of module 60140: one before the open day, so the day before it shows too.
pub fn initial_scroll_index(tiles: &[Tile], open: Option<i64>) -> Option<usize> {
    let index = tiles.iter().position(|tile| Some(tile.day) == open)?;
    Some(index.saturating_sub(1))
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{FixedOffset, Utc};
    use serde_json::json;

    /// Built from the field names `createFromServer` (module 65238) and `eh`/`en` (module 969935) read; not a recorded
    /// reply.
    fn fixture() -> Value {
        serde_json::from_str(include_str!(
            "../../../../tests/fixtures/shop_sequenced_offer_synthetic.json"
        ))
        .unwrap()
    }

    fn at(text: &str) -> i64 {
        parse_time(&json!(text)).unwrap()
    }

    #[test]
    fn promotions_parse_with_their_collectibles_metadata() {
        let promotions = parse_promotions(&fixture()["storefront_promotions"]);
        assert_eq!(promotions.len(), 2);
        let first = &promotions[0];
        assert_eq!(first.id, "1500000000000000003");
        assert_eq!(first.ends_at, Some(at("2026-12-04T20:00:00+00:00")));
        assert_eq!(
            first.collectibles,
            Some(Collectibles::Sequenced {
                collection_id: "1500000000000000100".into(),
                position: 3,
                style: CountdownStyle::Dark,
                show_cta: false,
                left: true,
            })
        );
        assert_eq!(promotions[1].collectibles, Some(Collectibles::Other));
    }

    #[test]
    fn offer_eligible_needs_an_earned_targeted_offer_first() {
        let list = |kind: &str, status: i64| {
            parse_promotions(&json!({"promotions": [{
                "id": "1", "reward_status": status,
                "tenant_metadata": {"collectibles": {"type": kind}}
            }]}))
        };
        assert!(offer_eligible(&list("TARGETED_OFFER", 1)));
        assert!(!offer_eligible(&list("TARGETED_OFFER", 2)));
        assert!(!offer_eligible(&list("COLLECTION_SALE", 1)));
        // The fixture's targeted offer is second: no entry.
        assert!(!offer_eligible(&parse_promotions(
            &fixture()["storefront_promotions"]
        )));
    }

    #[test]
    fn the_header_tab_comes_from_the_first_promotion() {
        let promotions = parse_promotions(&fixture()["storefront_promotions"]);
        // The fixture's first promotion names no tab.
        assert_eq!(nav_tab(&promotions), None);
        let sale = json!({"promotions": [{
            "id": "1", "tenant_metadata": {"collectibles": {
                "type": "COLLECTION_SEQUENCED_OFFER", "collection_id": "7",
                "navigation": {"tab": {"title": "Daily Deals", "icon": "TAG"}}}}
        }]});
        let tab = nav_tab(&parse_promotions(&sale)).cloned().unwrap();
        assert_eq!(tab.title, "Daily Deals");
        assert_eq!(tab.icon.as_deref(), Some("TAG"));
        assert_eq!(tab.collection_id, "7");
        let claim = |status: i64| {
            json!({"promotions": [{
                "id": "2", "reward_status": status, "tenant_metadata": {"collectibles": {
                    "type": "COLLECT_AND_CLAIM", "collection_id": "8",
                    "shared": {"navigation": {"tab": {"title": "Collect"}}}}}
            }]})
        };
        let open = parse_promotions(&claim(1));
        assert_eq!(
            nav_tab(&open).map(|tab| tab.title.as_str()),
            Some("Collect")
        );
        // A used-up reward drops the tab.
        assert_eq!(nav_tab(&parse_promotions(&claim(4))), None);
        // Only the first promotion counts.
        let later = json!({"promotions": [{"id": "0"}, sale["promotions"][0].clone()]});
        assert_eq!(nav_tab(&parse_promotions(&later)), None);
    }

    #[test]
    fn sequenced_offers_parse_every_day_and_its_art() {
        let offers = parse_sequenced_offers(&fixture()["sequenced_offers"]).unwrap();
        assert_eq!(offers.collection_id.as_deref(), Some("1500000000000000100"));
        assert_eq!(offers.days.len(), 5);
        assert_eq!(offers.days[0].position, 1);
        assert_eq!(offers.days[2].card_shape, "SMALL_SQUARE");
        assert!(offers.days[2].idle_animation.is_some());
        assert_eq!(offers.help_center_article_id.as_deref(), Some("123"));
    }

    #[test]
    fn the_hero_countdown_follows_the_first_live_promotion_of_the_collection() {
        let promotions = parse_promotions(&fixture()["storefront_promotions"]);
        let now = at("2026-12-04T12:00:00+00:00");
        let hero = hero_promotion(&promotions, "1500000000000000100", now).unwrap();
        assert_eq!(hero.percent_off, None);
        assert!(hero.left && !hero.show_cta);
        assert_eq!(hero.ends_at, at("2026-12-04T20:00:00+00:00"));
        // Another collection's hero, or after the end: no countdown.
        assert_eq!(hero_promotion(&promotions, "1", now), None);
        assert_eq!(
            hero_promotion(&promotions, "1500000000000000100", hero.ends_at),
            None
        );
    }

    #[test]
    fn a_sale_needs_a_fiat_percent_discount() {
        let mut sale = json!({
            "id": "9", "application_id": "1096190356233670716", "reward_type": 1,
            "starts_at": "2026-12-01T00:00:00+00:00", "ends_at": "2026-12-10T00:00:00+00:00",
            "reward_config": {"discount": {"id": "1", "type": 2, "amount": 25, "fiat_enabled": true}},
            "tenant_metadata": {"collectibles": {"type": "COLLECTION_SALE", "collection_id": "7", "countdown_style": "LIGHT"}}
        });
        let now = at("2026-12-04T00:00:00+00:00");
        let hero = hero_promotion(&[parse_promotion(&sale).unwrap()], "7", now).unwrap();
        assert_eq!(hero.percent_off, Some(25));
        assert_eq!(hero.style, CountdownStyle::Light);
        assert!(hero.show_cta && !hero.left);
        sale["reward_config"]["discount"]["fiat_enabled"] = json!(false);
        assert_eq!(
            hero_promotion(&[parse_promotion(&sale).unwrap()], "7", now),
            None
        );
    }

    #[test]
    fn day_states_follow_the_open_day_and_the_reveal() {
        let positions = [1, 2, 3, 4, 5];
        let hint = hint_position(&positions, Some(3));
        assert_eq!(hint, Some(4));
        let states: Vec<DayState> = positions
            .iter()
            .map(|p| day_state(*p, Some(3), hint, false))
            .collect();
        assert_eq!(
            states,
            [
                DayState::Revealed,
                DayState::Revealed,
                DayState::Openable,
                DayState::Hint,
                DayState::Locked
            ]
        );
        assert_eq!(day_state(3, Some(3), hint, true), DayState::Revealed);
        // Before the calendar opens the first day is the hint and the rest are locked.
        let hint = hint_position(&positions, None);
        assert_eq!(hint, Some(1));
        assert_eq!(day_state(1, None, hint, false), DayState::Hint);
        assert_eq!(day_state(2, None, hint, false), DayState::Locked);
    }

    #[test]
    fn tiles_pair_days_with_the_collection_products_in_order() {
        let fixture = fixture();
        let offers = parse_sequenced_offers(&fixture["sequenced_offers"]).unwrap();
        let products: Vec<String> = vec!["a".into(), "b".into(), "c".into()];
        let tiles = tiles(&offers, &products, Some(3), false);
        assert_eq!(tiles.len(), 5);
        assert_eq!(tiles[1].sku.as_deref(), Some("b"));
        assert_eq!(tiles[3].sku, None);
        assert_eq!(tiles[2].state, DayState::Openable);
        assert_eq!(
            tiles[4].reveal_date,
            Some(at("2026-12-02T20:00:00+00:00") + 4 * DAY_MS)
        );
        assert_eq!(initial_scroll_index(&tiles, Some(3)), Some(1));
        assert_eq!(initial_scroll_index(&tiles, Some(1)), Some(0));
        assert_eq!(initial_scroll_index(&tiles, None), None);
    }

    #[test]
    fn the_calendar_lives_until_its_end() {
        let offers = parse_sequenced_offers(&fixture()["sequenced_offers"]).unwrap();
        let end = offers.ends_at.unwrap();
        assert!(calendar_live(&offers, false, end - 1));
        assert!(!calendar_live(&offers, true, end));
        let open_ended = SequencedOffers {
            ends_at: None,
            ..offers.clone()
        };
        assert!(calendar_live(&open_ended, true, end));
        assert!(!calendar_live(&open_ended, false, end));
        assert!(!calendar_live(&SequencedOffers::default(), true, 0));
    }

    #[test]
    fn the_countdown_splits_into_two_digit_groups() {
        let end = at("2026-12-04T20:00:00+00:00");
        let parts = countdown(end - (8 * 3_600_000 + 45 * 60_000 + 57_000) + 400, end);
        assert_eq!(parts, [0, 8, 45, 56]);
        assert_eq!(countdown_groups(parts), ["08", "45", "56"]);
        let parts = countdown(end - (2 * DAY_MS + 3_000), end);
        assert_eq!(countdown_groups(parts), ["02", "00", "00", "03"]);
        assert!(countdown_done(countdown(end + 5, end)));
        assert!(!countdown_done(countdown(end - 1_000, end)));
    }

    #[test]
    fn reveal_dates_read_as_short_months_with_a_period() {
        let utc = Utc;
        let date = at("2026-12-05T20:00:00+00:00");
        assert_eq!(reveal_date_label(date, &utc).as_deref(), Some("Dec. 5"));
        let may = at("2026-05-05T12:00:00+00:00");
        assert_eq!(reveal_date_label(may, &utc).as_deref(), Some("May 5"));
        // The client's own zone decides the day.
        let istanbul = FixedOffset::east_opt(3 * 3600).unwrap();
        let late = at("2026-12-05T22:00:00+00:00");
        assert_eq!(
            reveal_date_label(late, &istanbul).as_deref(),
            Some("Dec. 6")
        );
    }

    #[test]
    fn a_reveal_keeps_only_the_collection_keys_of_that_user() {
        let mut reveals = Reveals::from_persisted(Some(&json!({
            "revealedDayKeys": ["u:c:1", "u:old:4", "other:c:2"]
        })));
        assert!(reveals.is_revealed("u", "c", 1));
        assert!(reveals.reveal("u", "c", 2));
        assert_eq!(reveals.0, ["u:c:1", "u:c:2"]);
        assert!(!reveals.reveal("u", "c", 2));
        assert_eq!(
            reveals.to_persisted(),
            json!({"revealedDayKeys": ["u:c:1", "u:c:2"]})
        );
        assert_eq!(Reveals::from_persisted(None), Reveals::default());
    }
}
