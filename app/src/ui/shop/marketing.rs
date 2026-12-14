//! The badge on the Shop row of the DM list: the marketing the server sets for the desktop Shop button
//! (`CollectiblesMarketingsStore.getMarketingBySurface(DESKTOP_SHOP_BUTTON)`, module 457421, read by `C` of module
//! 352373 and drawn by `fw`/`fN` of module 596339). The row shows it until the account dismisses the marketing's
//! version of the versioned dismissible content `COLLECTIBLES_SHOP_ENTRY_MARKETING` (422, module 256787), which
//! selecting the Shop does (`AUTO_DISMISS`).

use serde_json::Value;

/// The key of the marketing answer.
pub(in crate::ui) const MARKETING_KEY: &str = "shop:marketing";
/// `COLLECTIBLES_SHOP_ENTRY_MARKETING` (module 554146).
pub(in crate::ui) const ENTRY_MARKETING: u64 = 422;
/// `COLLECTIBLES_SHOP_ENTRY_MARKETING_COACHMARK` (module 554146): dismissed along with a coachmark marketing.
pub(in crate::ui) const ENTRY_MARKETING_COACHMARK: u64 = 869;
/// `DESKTOP_SHOP_BUTTON` (module 379197): the surface the answer keys the Shop button's marketing by.
const DESKTOP_SHOP_BUTTON: &str = "0";
/// The marketing types of module 488430 the button draws the badge for (`L` of module 352373): `BADGE`,
/// `COACHMARK` and `TAB_TOOLTIP`. `COACHTIP` and `BANNER` give the button nothing.
const BADGE: u64 = 1;
const COACHMARK: u64 = 3;
const TAB_TOOLTIP: u64 = 4;

/// `GET /users/@me/collectibles-marketing?platform=0` (`ed` of module 110676, `DESKTOP` of its platform enum), asked
/// for on `POST_CONNECTION_OPEN` by `CollectiblesMarketingManager` (module 596339).
pub(in crate::ui) fn marketing_route() -> &'static str {
    "/users/@me/collectibles-marketing?platform=0"
}

/// The desktop Shop button's marketing (`O`, `L` and `y` of module 110676, the fields the badge reads).
#[derive(Clone, Debug, PartialEq)]
pub(in crate::ui) struct EntryMarketing {
    pub kind: u64,
    pub version: u32,
    pub badge_text: Option<String>,
    /// `badge_countdown_ends_at`, in milliseconds since the epoch.
    pub countdown_ends_at: Option<i64>,
}

impl EntryMarketing {
    /// `D.fromServer` of module 110676: the entry of `marketings` under the desktop Shop button's surface, when its
    /// type is one the button shows.
    pub(in crate::ui) fn from_answer(body: &Value) -> Option<Self> {
        let entry = &body["marketings"][DESKTOP_SHOP_BUTTON];
        let kind = entry["type"].as_u64()?;
        if ![BADGE, COACHMARK, TAB_TOOLTIP].contains(&kind) {
            return None;
        }
        Some(Self {
            kind,
            version: entry["version"]
                .as_u64()
                .and_then(|version| u32::try_from(version).ok())
                .unwrap_or(0),
            badge_text: entry["badge_text"].as_str().map(str::to_owned),
            countdown_ends_at: entry["badge_countdown_ends_at"]
                .as_str()
                .and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok())
                .map(|at| at.timestamp_millis()),
        })
    }

    pub(in crate::ui) fn is_coachmark(&self) -> bool {
        self.kind == COACHMARK
    }
}

/// What gates the badge besides the marketing itself (`C` of module 352373 and `fw` of module 596339).
pub(in crate::ui) struct Gates {
    /// The first active promotions read has settled (`PromotionsStore`, module 412260).
    pub promotions_settled: bool,
    /// `COLLECTIBLES_SHOP_ENTRY_MARKETING` is still to show for the marketing's version (module 409145).
    pub content_visible: bool,
    /// The account is past the new-user cooldown (`P3` of module 68656).
    pub account_old_enough: bool,
    /// The Shop is the page in view: the row draws no badge (`if(t)return fR`).
    pub selected: bool,
}

/// The badge's label, or `None` when the row shows none. `fN` of module 596339: the days left of the countdown
/// (`xF3JRh`, `X` of module 808598 rounds the days up and drops an ended countdown), else the marketing's text, else
/// the badge's `NEW`; the badge's label is uppercase (`.badge_4guu7-{text-transform:uppercase}`).
pub(in crate::ui) fn badge_label(
    marketing: Option<&EntryMarketing>,
    gates: &Gates,
    now_ms: i64,
) -> Option<String> {
    let marketing = marketing?;
    if !gates.promotions_settled
        || !gates.content_visible
        || !gates.account_old_enough
        || gates.selected
    {
        return None;
    }
    let days = marketing
        .countdown_ends_at
        .map(|ends| ((ends - now_ms) as f64 / 86_400_000.).ceil())
        .filter(|days| *days > 0.);
    let text = match days {
        Some(days) => dc_intl::format("xF3JRh", &[("days", dc_intl::Arg::Num(days))]),
        None => match marketing.badge_text.as_deref() {
            Some(text) if !text.is_empty() => text.to_owned(),
            _ => dc_intl::tr("NEW").to_owned(),
        },
    };
    Some(dc_intl::uppercase(&text))
}

impl super::Root {
    /// `POST_CONNECTION_OPEN`: the Shop button's marketing (`CollectiblesMarketingManager`, module 596339) and the
    /// active promotions it waits for (`onPostConnectionOpen` of module 463398).
    pub(in crate::ui) fn shop_entry_marketing_fetch(&mut self) {
        let _ = self.requests.send(crate::net::Request::Fetch {
            key: MARKETING_KEY.to_owned(),
            route: marketing_route().to_owned(),
        });
        let _ = self.requests.send(crate::net::Request::Rest {
            key: Some(crate::ui::nitro::OUTBOUND_PROMOTIONS_KEY.to_owned()),
            method: reqwest::Method::GET,
            route: crate::ui::third_party_promos::active_promotions_route(dc_intl::locale()),
            body: None,
        });
    }

    /// The label of the Shop row's badge, or `None` when it draws none.
    pub(in crate::ui) fn shop_button_badge(&self) -> Option<String> {
        let marketing = self.shop.entry_marketing.as_ref()?;
        let now = chrono::Utc::now().timestamp_millis();
        let gates = Gates {
            promotions_settled: self.shop.promotions_settled,
            content_visible: self
                .stores
                .versioned_content_visible(ENTRY_MARKETING, marketing.version),
            account_old_enough: self
                .stores
                .current_user
                .as_ref()
                .is_some_and(|user| !crate::ui::profile::new_account(user.id, now)),
            selected: self.shop.open,
        };
        badge_label(Some(marketing), &gates, now)
    }

    /// Selecting the Shop dismisses the marketing's version (`dismissShopButtonDC(AUTO_DISMISS)` of module 352373,
    /// with the coachmark's own content for a coachmark, `o` of `fw` in module 596339), kept in the account's
    /// settings as the official client keeps it.
    pub(in crate::ui) fn shop_entry_marketing_dismiss(&mut self) {
        let Some(marketing) = self.shop.entry_marketing.clone() else {
            return;
        };
        // Only a marketing the button shows is dismissed: `L` of module 352373 is null before the promotions settle.
        if !self.shop.promotions_settled
            || !self
                .stores
                .versioned_content_visible(ENTRY_MARKETING, marketing.version)
        {
            return;
        }
        let now = u64::try_from(chrono::Utc::now().timestamp_millis()).unwrap_or(0);
        let mut contents = vec![ENTRY_MARKETING];
        if marketing.is_coachmark() {
            contents.insert(0, ENTRY_MARKETING_COACHMARK);
        }
        for content in contents {
            let patch = self
                .stores
                .dismiss_versioned(content, marketing.version, now);
            if !patch.is_empty() && !crate::storage::settings_writes_blocked() {
                let _ = self.requests.send(crate::net::Request::Rest {
                    key: None,
                    method: reqwest::Method::PATCH,
                    route: "/users/@me/settings-proto/1".into(),
                    body: Some(serde_json::json!({ "settings": patch })),
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const OPEN: Gates = Gates {
        promotions_settled: true,
        content_visible: true,
        account_old_enough: true,
        selected: false,
    };

    fn badge(version: u64) -> Value {
        json!({"marketings": {"0": {"type": 1, "version": version}}})
    }

    #[test]
    fn the_desktop_button_reads_its_own_surface_and_the_types_it_shows() {
        let marketing = EntryMarketing::from_answer(&badge(3)).unwrap();
        assert_eq!(marketing.version, 3);
        assert!(!marketing.is_coachmark());
        for (kind, shown) in [(0, false), (1, true), (2, false), (3, true), (4, true)] {
            let body = json!({"marketings": {"0": {"type": kind, "version": 1}}});
            assert_eq!(
                EntryMarketing::from_answer(&body).is_some(),
                shown,
                "type {kind}"
            );
        }
        // The mobile button's marketing is not the desktop one's.
        let mobile = json!({"marketings": {"1": {"type": 1, "version": 1}}});
        assert_eq!(EntryMarketing::from_answer(&mobile), None);
        assert_eq!(EntryMarketing::from_answer(&json!({})), None);
    }

    #[test]
    fn the_badge_waits_for_every_gate() {
        let marketing = EntryMarketing::from_answer(&badge(1)).unwrap();
        assert_eq!(
            badge_label(Some(&marketing), &OPEN, 0).as_deref(),
            Some(dc_intl::uppercase(dc_intl::tr("NEW")).as_str())
        );
        assert_eq!(badge_label(None, &OPEN, 0), None);
        for gates in [
            Gates {
                promotions_settled: false,
                ..OPEN
            },
            Gates {
                content_visible: false,
                ..OPEN
            },
            Gates {
                account_old_enough: false,
                ..OPEN
            },
            Gates {
                selected: true,
                ..OPEN
            },
        ] {
            assert_eq!(badge_label(Some(&marketing), &gates, 0), None);
        }
    }

    #[test]
    fn the_label_is_the_countdown_then_the_text_then_new() {
        let body = json!({"marketings": {"0": {
            "type": 1, "version": 1, "badge_text": "Drop",
            "badge_countdown_ends_at": "2026-12-06T12:00:00+00:00"
        }}});
        let marketing = EntryMarketing::from_answer(&body).unwrap();
        let ends = marketing.countdown_ends_at.unwrap();
        let counted = badge_label(Some(&marketing), &OPEN, ends - 86_400_000 - 1).unwrap();
        assert_eq!(
            counted,
            dc_intl::uppercase(&dc_intl::format(
                "xF3JRh",
                &[("days", dc_intl::Arg::Num(2.))]
            ))
        );
        assert_ne!(counted, "DROP");
        // An ended countdown leaves the marketing's text.
        assert_eq!(
            badge_label(Some(&marketing), &OPEN, ends).as_deref(),
            Some("DROP")
        );
    }
}
