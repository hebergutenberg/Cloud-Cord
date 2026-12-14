//! The Nitro page of user settings (`nitro_setting`, `aH` of module 886268 without the brand refresh): the hero card,
//! the two plan cards (module 543213 `qu`), the favourite perks and the comparison table (module 403227), with the real
//! plans and prices. The page is laid out in flow by the official rules (`container_yZ_lS-` and the classes of each
//! part), so a longer translation grows its box instead of running into the next one; the English layout lands on the
//! bounds of `design/dom/settings/nitro-darker-cozy.json`.
//!
//! Not drawn: the plan card mascots, the hero sparkles and the table's plan logos (artwork of the official page).
//! A subscriber's page (module 886268 `aR`) opens on a card pointing at Subscriptions, and its subscribe buttons read
//! and act by the subscription (module 572079): Current Plan, Upgrade, or disabled.
//!
//! Prices are `Intl.NumberFormat` currency strings in the official client (module 580630 `$g`); here they are written
//! as en-US writes them whatever the locale, since the locale's currency patterns are not in the compiled ICU data.

use super::Root;
use super::client_theme::solid;
use crate::parity::Parity;
use crate::ui::nitro::{oklab, rgb};
use crate::ui::{color, icon, tooltip};
use dc_state::premium::{PremiumType, SubscribeCta, Subscription, sku};
use gpui::{
    AnyElement, Context, FontWeight, IntoElement, div, linear_color_stop, linear_gradient,
    prelude::*, px, rgba,
};

/// The sidebar label of the Subscriptions page, as the settings navigation matches it.
const SUBSCRIPTIONS_PAGE: &str = "Subscriptions";

/// Nitro Perk Card eligibility state (module 51965: `rJbFM3`, `2S/5mX`, `GcPSts`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)]
pub(in crate::ui) enum PerkEligibility {
    CanClaim,
    Upsell,
    BlockedTrial,
    BlockedOther,
}

impl PerkEligibility {
    /// Disabled tooltip text for locked perks (`2S/5mX` on trial, `GcPSts` otherwise).
    pub(in crate::ui) fn locked_tooltip(self) -> Option<&'static str> {
        match self {
            Self::BlockedTrial => Some(dc_intl::t("2S/5mX")),
            Self::BlockedOther => Some(dc_intl::t("GcPSts")),
            Self::CanClaim | Self::Upsell => None,
        }
    }
}

/// The perk card pictures, in the page's order (`emoji`, `streaming`, `upload`, `customAppIcons`, `soundboard`,
/// `videoBackground`, `superReactions`, `stickersPremiumPerk`, `badgeAlt`): art name, url, width, height, from the
/// capture (`perksCardArt_hNerlt`).
pub(in crate::ui) const PERK_ART: [(&str, &str, f32, f32); 9] = [
    (
        "perk-emoji",
        "https://discordapp.com/assets/d8edaaf5cb32248f.svg",
        210.,
        105.78,
    ),
    (
        "perk-hd",
        "https://discordapp.com/assets/3bcdc01b26c7f691.svg",
        175.,
        116.27,
    ),
    (
        "perk-upload",
        "https://discordapp.com/assets/010eae6a6dbacc63.svg",
        220.,
        105.05,
    ),
    (
        "perk-app-icons",
        "https://cdn.discordapp.com/assets/content/bca160c31fc5390dd2b41d90060edcc912a45f6ab3beab44ea79e16bf1f6530f.png",
        230.,
        115.,
    ),
    (
        "perk-sounds",
        "https://discordapp.com/assets/bd6751720573fb38.svg",
        159.72,
        132.,
    ),
    (
        "perk-video",
        "https://discordapp.com/assets/1eb1b74667b4c0f0.svg",
        222.,
        132.,
    ),
    (
        "perk-reactions",
        "https://discordapp.com/assets/99b308eabe7fcfd2.svg",
        220.,
        132.,
    ),
    (
        "perk-stickers",
        "https://discordapp.com/assets/0838bda6ecd20d91.svg",
        222.,
        109.75,
    ),
    (
        "perk-badge",
        "https://discordapp.com/assets/42e77ef3b6c4c1bb.svg",
        151.,
        110.,
    ),
];

/// `Xq` of module 255438 for a size in bytes, in kibibytes: whole megabytes below a gigabyte, else gigabytes to one
/// decimal; `spaced` picks `cS889N`/`yhEXX7` ("50 MB") over `pIn7Af`/`TbMX9D` ("50MB").
pub(in crate::ui) fn file_size_label(bytes: u64, spaced: bool) -> String {
    let megabytes = (bytes as f64 / 1024. / 1024.).ceil();
    let (key, size) = if megabytes < 1024. {
        (if spaced { "cS889N" } else { "pIn7Af" }, megabytes)
    } else {
        (
            if spaced { "yhEXX7" } else { "TbMX9D" },
            (megabytes / 1024. * 10.).round() / 10.,
        )
    };
    dc_intl::format(key, &[("size", dc_intl::Arg::Num(size))])
}

/// `EJ` of module 722178: a tier's largest upload, as the marketing copy writes it.
fn max_upload_label(tier: PremiumType, spaced: bool) -> String {
    file_size_label(tier.max_upload_bytes(true), spaced)
}

/// `l9` of module 580630: the share as a percent (`Intl.NumberFormat(locale, {style: "percent"})`). The locale's
/// percent pattern is not in the compiled ICU data, so the number is the locale's and the sign follows it as in en-US.
fn percent_label(share: f64) -> String {
    format!("{}%", dc_intl::number(share * 100.))
}

/// `FJ` of module 722178 for a month: `FPybU7`.
fn month_label() -> &'static str {
    dc_intl::t("FPybU7")
}

/// The plan card's price line (module 156601): the price, " / " and the interval.
pub(in crate::ui) fn price_per_interval(price: &str) -> (String, String) {
    (price.to_owned(), format!(" / {}", month_label()))
}

/// `formatPriceString` of module 722178: the price, a slash and the interval, as the comparison table writes it.
pub(in crate::ui) fn price_slash_month(price: &str) -> String {
    format!("{price}/{}", month_label())
}

/// A cell of the comparison table.
enum Cell {
    Included,
    No,
    Text(String),
}
use Cell::{Included, No, Text};

/// The rows of the comparison table (module 403227, the full-premium list): label, Nitro Basic, Nitro.
fn table_rows() -> Vec<(String, Cell, Cell)> {
    let key = |key: &'static str| dc_intl::t(key).to_owned();
    vec![
        (key("vaDeDV"), Included, Included),
        (key("DmfiwT"), Included, Included),
        (key("OuItFi"), Included, Included),
        (key("9kRJS8"), Included, Included),
        (
            key("ufhQC+"),
            Text(max_upload_label(PremiumType::Basic, true)),
            Text(max_upload_label(PremiumType::Nitro, true)),
        ),
        (key("VwxlMw"), No, Text(key("XdN6KU"))),
        (
            dc_intl::t!("nyhDpw", numBoosts = 2., percentageOff = percent_label(0.3)),
            No,
            Included,
        ),
        (key("tFbcuM"), No, Included),
        // Row 9 reads a message of another table (`86GtGH` of module 842671), not in the dumped catalogs; `OLtTrt` of
        // the page module has the same English.
        (key("OLtTrt"), No, Included),
        (key("aR/zTk"), No, Included),
        (key("IzrZHz"), No, Included),
        (key("HwNg/Z"), No, Included),
        (key("y+HHL9"), Included, Included),
        (key("qQxxVc"), Included, Included),
        (key("xi0NBE"), No, Included),
        (key("MfsUHm"), No, Included),
        (key("il8+nC"), No, Included),
        (dc_intl::t!("8crdzJ", maxChars = 4000.), No, Included),
        (key("93xPy3"), No, Included),
        (key("5BJqNF"), No, Included),
    ]
}

/// The perk cards (`usePerkCards` of module 886268, in the page's order): title and text.
fn perks() -> [(String, String); 9] {
    let upload = max_upload_label(PremiumType::Nitro, false);
    let key = |key: &'static str| dc_intl::t(key).to_owned();
    [
        (key("R2IV/Q"), key("R5Xag2")),
        (key("RSXQYO"), key("ymCPxp")),
        (
            dc_intl::t!("jqhAdL", premiumMaxSize = upload.as_str()),
            dc_intl::t!("HI+cfm", premiumMaxSize = upload.as_str()),
        ),
        (key("OuItFi"), key("mPyrE6")),
        (key("lGcW+c"), key("/fDyO+")),
        (key("NaGpTf"), key("A8O/Qw")),
        (key("uZt5q/"), key("ZK3ZoX")),
        (key("tzdIwI"), key("hJG8ZN")),
        (key("5cYMu0"), key("vxk9va")),
    ]
}

/// A plan card's feature lines (module 291029: `fB` for Nitro Basic, `Oc` for Nitro): icon and text.
/// The plan cards' feature lines (module 291029 `fB` for Basic, `Oc` for Nitro), `(icon, text)`; shared by the Nitro
/// home tab and the Select Plan modal.
pub(in crate::ui) fn plan_features(nitro: bool) -> Vec<(&'static str, String)> {
    let tier = if nitro {
        PremiumType::Nitro
    } else {
        PremiumType::Basic
    };
    let upload = (
        if nitro {
            "nitroplan_1gb_uploads"
        } else {
            "nitroplan_50mb_uploads"
        },
        dc_intl::t!("p8QVLT", maxUploadPremium = max_upload_label(tier, false)),
    );
    let line = |glyph: &'static str, key: &'static str| (glyph, dc_intl::t(key).to_owned());
    if nitro {
        vec![
            upload,
            line("nitroplan_custom_emoji_anywhere", "KjrZ8Z"),
            line("nitroplan_unlimited_super_reactions", "taMwg/"),
            line("nitroplan_hd_video_streaming", "W180bY"),
            line("nitroplan_2_server_boosts", "cdfuUU"),
            line("nitroplan_custom_profiles_and_more", "CNIZfy"),
        ]
    } else {
        vec![
            upload,
            line("nitroplan_custom_emoji_anywhere", "KjrZ8Z"),
            line("nitroplan_unlimited_super_reactions", "taMwg/"),
            line("nitroplan_special_nitro_badge_on_your_profile", "8ukxAW"),
        ]
    }
}

fn text(
    value: impl Into<gpui::SharedString>,
    size: f32,
    line: f32,
    weight: f32,
    tint: &str,
) -> gpui::Div {
    div()
        .text_size(px(size))
        .line_height(px(line))
        .font_weight(FontWeight(weight))
        .text_color(color(tint))
        .child(value.into())
}

/// `display-md` and the plan wordmarks: the Nitro display face, bold and upright, upper case in the locale.
fn display(value: &str, size: f32, line: f32) -> gpui::Div {
    div()
        .font_family(crate::ui::nitro::NITRO_FONT)
        .text_size(px(size))
        .line_height(px(line))
        .font_weight(FontWeight(700.))
        .text_color(color("--text-strong"))
        .child(dc_intl::uppercase(value))
}

/// `heading-xxl/semibold`, centred: the section titles of the page.
fn section_title(value: &str) -> gpui::Div {
    text(value.to_owned(), 32., 40., 600., "--text-strong")
        .w_full()
        .text_center()
}

/// How wide a page button is: the hero's `button_7GLVMr` (at least 160, else its label and padding), or the plan
/// card's, which fills the card.
#[derive(Clone, Copy)]
enum ButtonWidth {
    Min160,
    Full,
}

impl Root {
    /// A subscribe or gift button of the page. `cta` is a subscribe button's text and state for the account's
    /// subscription (module 572079); a disabled one is half opaque, does nothing and may explain itself on hover.
    #[allow(clippy::too_many_arguments)]
    fn settings_outline_button(
        &self,
        id: &'static str,
        label: &'static str,
        glyph: &'static str,
        filled: bool,
        width: ButtonWidth,
        cx: &mut Context<Self>,
        gift: bool,
        plan_sku: Option<u64>,
        cta: Option<SubscribeCta>,
    ) -> AnyElement {
        let disabled = cta.as_ref().is_some_and(|cta| cta.disabled);
        let tip = cta.as_ref().and_then(|cta| cta.tooltip);
        let label = cta.as_ref().map_or(label, |cta| cta.text);
        let button = div()
            .id(id)
            .map(|this| match width {
                ButtonWidth::Min160 => this.min_w(px(160.)),
                ButtonWidth::Full => this.w_full(),
            })
            .h(px(40.))
            // `.button_9OQtot` at the medium size: 7px over 15px inside the 1px border.
            .px(px(15.))
            .rounded(px(8.))
            .border_1()
            .border_color(if filled {
                rgba(0xffffff14)
            } else {
                rgba(0xffffffff)
            })
            .when(filled, |this| this.bg(rgba(0xffffffff)))
            // `.button:disabled`: not-allowed and half opaque.
            .when(disabled, |this| this.opacity(0.5).cursor_not_allowed())
            .when(!disabled, |this| this.cursor_pointer())
            .flex()
            .items_center()
            .justify_center()
            .gap(px(4.))
            .text_size(px(16.))
            .line_height(px(18.))
            .font_weight(FontWeight(500.))
            .text_color(if filled {
                rgb(88, 101, 242)
            } else {
                rgba(0xffffffff).into()
            })
            .children(
                (!glyph.is_empty())
                    .then(|| icon(glyph, 20., if filled { "--brand-500" } else { "--white" })),
            )
            .child(div().whitespace_nowrap().child(label))
            .when(!disabled, |this| {
                this.on_click(cx.listener(move |this, _, _, cx| {
                    if !gift && let Some(sku) = plan_sku {
                        this.open_checkout(sku, false, cx);
                    } else {
                        this.open_purchase(gift, cx);
                    }
                }))
            });
        match tip {
            Some(tip) => self
                .with_tip(
                    format!("{id}-tip"),
                    tooltip::Tip::text(tip, tooltip::Side::Top),
                    button,
                    cx,
                )
                .into_any_element(),
            None => button.into_any_element(),
        }
    }

    /// A plan card (`Y` and `Q` of module 543213): `card_1nVkKR`, a column of 24px padding whose button keeps to the
    /// bottom (`justify-content: space-between`), half the row each.
    fn settings_plan_card(&self, nitro: bool, cx: &mut Context<Self>) -> AnyElement {
        let plan_sku = if nitro { sku::TIER_2 } else { sku::TIER_0 };
        let price = self
            .plan_price(plan_sku, false)
            .map(|price| price.display());
        // Sampled from settings-full/nitro-01: the cards run left to right, 10px in and 10px from the edge
        // (85,101,240) to (2,123,195) and (134,71,196) to (170,92,139), constant down the card.
        let (from, to) = if nitro {
            (rgb(134, 71, 196), rgb(170, 92, 139))
        } else {
            (rgb(85, 101, 240), rgb(2, 123, 195))
        };
        // The wordmark (`title_1nVkKR`, 8px under it): Nitro Basic's is an inline 40px SVG on a line 3px deeper, Nitro's
        // a 24px block. The display text standing in for it sits 12px above the box, where the artwork's letters fall.
        let (title, title_height) = if nitro {
            (dc_intl::t("lG6a5x"), 24.)
        } else {
            (dc_intl::t("t9uG/o"), 43.)
        };
        let wordmark = div().relative().h(px(title_height)).mb(px(8.)).child(
            div()
                .absolute()
                .top(px(-12.))
                .left_0()
                .child(display(title, 28., 30.)),
        );
        let price_line = price.map(|price| {
            let (amount, interval) = price_per_interval(&price);
            // `pricePerInterval_S0tnPR`: `heading-sm/medium` at weight 200, the amount bold, 18px under it.
            div()
                .mb(px(18.))
                .flex()
                .flex_wrap()
                .items_baseline()
                .child(text(amount, 16., 20., 700., "--white"))
                .child(text(interval, 16., 20., 200., "--white"))
        });
        let features =
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .children(plan_features(nitro).into_iter().map(|(glyph, line)| {
                    // `item_1nVkKR`: a row centred on the 24px icon, 8px after it; the text wraps in what is left.
                    div()
                        .flex()
                        .items_center()
                        .min_h(px(24.))
                        .child(
                            div()
                                .flex_none()
                                .mr(px(8.))
                                .child(icon(glyph, 24., "--white")),
                        )
                        .child(text(line, 16., 20., 400., "--white").flex_1().min_w(px(0.)))
                }));
        div()
            .relative()
            .flex_1()
            .min_w(px(0.))
            .p(px(24.))
            .rounded(px(16.))
            .bg(linear_gradient(
                90.,
                linear_color_stop(from, 0.),
                linear_color_stop(to, 1.),
            ))
            .flex()
            .flex_col()
            .justify_between()
            .child(div().child(wordmark).children(price_line).child(features))
            .child(
                // `subButton_1nVkKR`: 60px under the features.
                div().mt(px(60.)).child(self.settings_outline_button(
                    if nitro {
                        "settings-nitro-subscribe"
                    } else {
                        "settings-basic-subscribe"
                    },
                    dc_intl::t("2pG5Ga"),
                    // The captured plan card buttons carry no wheel (the hero's do).
                    "",
                    nitro,
                    ButtonWidth::Full,
                    cx,
                    false,
                    Some(plan_sku),
                    // `tier0CTAButton` and `tier2CTAButton`: Current Plan, Upgrade or a disabled Subscribe by tier.
                    Some(self.subscribe_cta(Some(plan_sku))),
                )),
            )
            .into_any_element()
    }

    /// A perk card (`ab` of module 886268, `perkCard_hNerlt`): the picture over the title and text, 32px over 24px of
    /// padding inside a 1px border; the text keeps to the bottom, and a longer one makes the card taller.
    fn perk_card(&self, title: String, body: String, index: usize) -> AnyElement {
        let (name, _, art_w, art_h) = PERK_ART[index];
        div()
            .w(px(340.))
            .rounded(px(16.))
            .border_1()
            .border_color(color("--border-subtle"))
            .bg(solid("--background-surface-high"))
            .py(px(32.))
            .px(px(24.))
            .flex()
            .flex_col()
            .items_center()
            .justify_between()
            .child(self.nitro_art(name, art_w, art_h))
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .items_center()
                    .text_center()
                    // `perkCardHeading_hNerlt`: `heading-lg/semibold`, 16px over and 8px under.
                    .child(
                        text(title, 20., 24., 600., "--text-strong")
                            .mt(px(16.))
                            .mb(px(8.)),
                    )
                    // `perkCardDescription_hNerlt`: `body-sm/normal`, at least two lines high.
                    .child(text(body, 14., 18., 400., "--text-default").min_h(px(36.)))
                    .when_some(
                        {
                            let elig = if self
                                .premium_subscription()
                                .is_some_and(|s| s.trial_id.is_some())
                            {
                                PerkEligibility::BlockedTrial
                            } else {
                                PerkEligibility::CanClaim
                            };
                            elig.locked_tooltip()
                        },
                        |col, tip_msg| {
                            // Module 51965: locked perk button (`rJbFM3` "Not Available Yet") with `2S/5mX`/`GcPSts` tooltip.
                            col.child(
                                div()
                                    .mt(px(8.))
                                    .h(px(28.))
                                    .px(px(12.))
                                    .rounded(px(6.))
                                    .bg(color("--background-mod-subtle"))
                                    .opacity(0.65)
                                    .flex()
                                    .items_center()
                                    .gap(px(4.))
                                    .child(icon("access_lock", 12., "--text-muted"))
                                    .child(text(
                                        dc_intl::t("rJbFM3"),
                                        12.,
                                        16.,
                                        600.,
                                        "--text-muted",
                                    )),
                            )
                            .child(
                                div()
                                    .mt(px(2.))
                                    .text_size(px(10.))
                                    .line_height(px(13.))
                                    .text_color(color("--text-muted"))
                                    .child(tip_msg),
                            )
                        },
                    ),
            )
            .into_any_element()
    }

    /// A value cell of the table (`cell_02LA0a`, 208 wide, centred): a check (`tq+6t/` for screen readers), a cross
    /// (`l4qZrp`) or `body-md/semibold` text.
    fn compare_cell(value: Cell) -> AnyElement {
        let cell = div()
            .flex_none()
            .w(px(208.))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .text_center();
        match value {
            Included => cell.child(icon("nitrocmp_check", 24., "--interactive-text-active")),
            No => cell.child(icon("nitrocmp_cross", 24., "--icon-muted")),
            Text(value) => cell.child(text(value, 16., 20., 600., "--text-strong")),
        }
        .into_any_element()
    }

    /// A row of the table (`row_02LA0a`): at least 68 high with its 1px `--border-muted` rule, the label
    /// (`labelCell_02LA0a`, the width the two value columns leave, at least 120) wrapping in its own cell.
    fn compare_row(label: AnyElement, basic: Cell, nitro: Cell, border: bool) -> AnyElement {
        div()
            .flex()
            .min_h(px(68.))
            .when(border, |row| {
                row.border_b_1().border_color(color("--border-muted"))
            })
            .child(
                div()
                    .flex_1()
                    .min_w(px(120.))
                    .flex()
                    .items_center()
                    .child(label),
            )
            .child(Self::compare_cell(basic))
            .child(Self::compare_cell(nitro))
            .into_any_element()
    }

    /// The comparison table (module 403227, `hideCTAs`): its title 44px over the table, the Nitro column framed.
    fn compare_table(&self) -> AnyElement {
        let basic = self
            .plan_price(sku::TIER_0, false)
            .map(|price| price_slash_month(&price.display()))
            .unwrap_or_default();
        let nitro = self
            .plan_price(sku::TIER_2, false)
            .map(|price| price_slash_month(&price.display()))
            .unwrap_or_default();
        let label =
            |value: String| text(value, 14., 18., 400., "--text-default").into_any_element();
        let rows = table_rows();
        let count = rows.len();
        let mut table = div()
            .flex()
            .flex_col()
            // `headerRow_02LA0a`: 24px down, at least 56 high, its label at the top.
            .child(
                div()
                    .mt(px(24.))
                    .min_h(px(56.))
                    .flex()
                    .border_b_1()
                    .border_color(color("--border-muted"))
                    .child(div().flex_1().min_w(px(120.)).child(text(
                        dc_intl::t("ED4UVD"),
                        20.,
                        24.,
                        600.,
                        "--text-strong",
                    )))
                    .child(div().flex_none().w(px(416.))),
            )
            .child(Self::compare_row(
                label(dc_intl::t("09yRK3").to_owned()),
                Text(basic),
                Text(nitro),
                true,
            ));
        for (index, (name, basic, nitro)) in rows.into_iter().enumerate() {
            // The last row has no rule (`withBottomBorder: false`).
            table = table.child(Self::compare_row(
                label(name),
                basic,
                nitro,
                index + 1 < count,
            ));
        }
        // `hideCTAs`: a short closing row (`shortRow_02LA0a`) under which the Nitro frame rounds off.
        table = table.child(div().min_h(px(20.)));
        div()
            .w_full()
            .flex()
            .justify_center()
            .child(
                div()
                    .w_full()
                    .max_w(px(700.))
                    .flex()
                    .flex_col()
                    .child(section_title(dc_intl::t("FIbMh9")).mb(px(44.)))
                    .child(
                        // `tableWrapper_02LA0a`: 2px of padding around the table, the Nitro column's frame over it.
                        div()
                            .relative()
                            .p(px(2.))
                            .child(table)
                            .child(
                                div()
                                    .absolute()
                                    .top_0()
                                    .right_0()
                                    .bottom_0()
                                    .w(px(212.))
                                    .rounded(px(12.))
                                    .border_2()
                                    .border_color(rgb(184, 69, 193))
                                    .bg(linear_gradient(
                                        180.,
                                        linear_color_stop(rgb(61, 38, 99), 0.),
                                        linear_color_stop(rgb(24, 22, 33), 0.1),
                                    )),
                            )
                            .child(
                                // `mostPopularPill_02LA0a`: centred on the frame's top edge, 12px up.
                                div()
                                    .absolute()
                                    .top(px(-10.))
                                    .right_0()
                                    .w(px(212.))
                                    .flex()
                                    .justify_center()
                                    .child(
                                        div()
                                            .h(px(24.))
                                            .px(px(12.))
                                            .rounded(px(12.))
                                            .bg(rgb(89, 31, 114))
                                            .flex()
                                            .items_center()
                                            .child(text(
                                                dc_intl::t("o/oRJB"),
                                                12.,
                                                16.,
                                                600.,
                                                "--white",
                                            )),
                                    ),
                            ),
                    ),
            )
            .into_any_element()
    }

    /// The hero (`aU` of module 886268 in settings, `container_7GLVMr settingsContainer_7GLVMr`): 330px high, its
    /// column (`settingsTextContainer_7GLVMr`, at most 500 wide) centred both ways, so a longer title or line moves
    /// the column up and down inside the card instead of running into what follows.
    fn settings_nitro_hero(&self, cx: &mut Context<Self>) -> AnyElement {
        let starting = self
            .plan_price(sku::TIER_0, false)
            .map(|price| dc_intl::t!("kt9wxs", cheapestMonthlyPrice = price.display()))
            .unwrap_or_default();
        div()
            .relative()
            .w_full()
            .h(px(330.))
            .rounded(px(16.))
            .bg(linear_gradient(
                180.,
                linear_color_stop(rgb(52, 51, 190), 0.),
                linear_color_stop(rgb(70, 112, 228), 0.78),
            ))
            .flex()
            .items_center()
            .justify_center()
            .text_center()
            .child(
                div()
                    .absolute()
                    .bottom_0()
                    .left_0()
                    .right_0()
                    .h(px(70.))
                    .rounded_b(px(16.))
                    .bg(linear_gradient(
                        180.,
                        linear_color_stop(oklab(0.6, 0.1, -0.16, 0.), 0.),
                        linear_color_stop(rgb(214, 128, 238), 1.),
                    )),
            )
            .child(
                div()
                    .relative()
                    .w(px(500.))
                    .max_w_full()
                    .flex()
                    .flex_col()
                    .items_center()
                    // `display-md` in `text-overlay-light`.
                    .child(
                        display(dc_intl::t("YCZldK"), 32., 34.)
                            .w_full()
                            .text_center()
                            .text_color(color("--white")),
                    )
                    // `description_7GLVMr descriptionBottomMargin_7GLVMr`: `body-lg/normal`, 24px over and 32px under.
                    .child(
                        text(starting, 20., 24., 400., "--white")
                            .w_full()
                            .text_center()
                            .mt(px(24.))
                            .mb(px(32.)),
                    )
                    // `buttonContainer_7GLVMr`: the two buttons centred, 16px apart.
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .justify_center()
                            .items_center()
                            .gap(px(16.))
                            .child(self.settings_outline_button(
                                "settings-nitro-hero-subscribe",
                                dc_intl::t("2pG5Ga"),
                                "nitro_wheel",
                                true,
                                ButtonWidth::Min160,
                                cx,
                                false,
                                self.hero_upgrade_sku(),
                                // The hero asks for Nitro only from a Basic or Classic subscriber (`C` of the page).
                                Some(self.subscribe_cta(self.hero_upgrade_sku())),
                            ))
                            .child(self.settings_outline_button(
                                "settings-nitro-hero-gift",
                                dc_intl::t("Ve9Ge6"),
                                "gift",
                                false,
                                ButtonWidth::Min160,
                                cx,
                                true,
                                None,
                                None,
                            )),
                    ),
            )
            .child(
                // `wishlistButton_yZ_lS-`: 16px in from the top right corner. Module 521440's tooltip (`cjmnm6`).
                div().absolute().top(px(16.)).right(px(16.)).child(
                    self.with_tip(
                        "settings-nitro-hero-wishlist-tip".to_owned(),
                        tooltip::Tip::text(dc_intl::t("cjmnm6"), tooltip::Side::Top),
                        div()
                            .id("settings-nitro-hero-wishlist")
                            .size(px(40.))
                            .rounded(px(8.))
                            .bg(rgba(0x0000008f))
                            .hover(|s| s.bg(rgba(0x000000b3)))
                            .border_1()
                            .border_color(color("--border-subtle"))
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icon("golive_heart", 20., "--white"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.open_shop(cx);
                            })),
                        cx,
                    ),
                ),
            )
            .into_any_element()
    }

    pub(super) fn nitro_settings_body(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut perk_rows = Vec::new();
        let mut perks = perks().into_iter().enumerate();
        while let Some((index, (title, body))) = perks.next() {
            // `perkCardContainer_hNerlt` in a 696px column: two 340px columns 16px apart, a row as tall as its taller
            // card.
            let mut row = div()
                .flex()
                .gap(px(16.))
                .child(self.perk_card(title, body, index));
            if let Some((index, (title, body))) = perks.next() {
                row = row.child(self.perk_card(title, body, index));
            }
            perk_rows.push(row);
        }
        let notice = self
            .premium_subscription()
            .and_then(|subscription| self.manage_notice(&subscription, cx));
        // `container_yZ_lS-`: a column, 60px of padding under it, 90px of which the next box overlaps. The page sits
        // 9px under the content's top (the setting's 8px padding under a 1px rule) and keeps the setting's 8px under
        // it.
        div()
            .w_full()
            .pt(px(9.))
            .pb(px(8.))
            .child(
                div()
                    .w(px(696.))
                    .flex()
                    .flex_col()
                    .items_center()
                    .pb(px(60.))
                    .mb(px(-90.))
                    // `existingSubscriberSpacing_yZ_lS-`: 24px under the notice.
                    .children(notice.map(|notice| div().w_full().mb(px(24.)).child(notice)))
                    // `heroWrapper_yZ_lS-` with `settingsContainer_7GLVMr`'s 24px under it.
                    .child(
                        div()
                            .parity("nitro-hero")
                            .w_full()
                            .mb(px(24.))
                            .child(self.settings_nitro_hero(cx)),
                    )
                    // `premiumTierCardsContainerSettings_yZ_lS-` and `premiumCards_1nVkKR`: 60px under, cards 24px apart.
                    .child(
                        div()
                            .parity("nitro-plans")
                            .w_full()
                            .max_w(px(824.))
                            .mb(px(60.))
                            .flex()
                            .gap(px(24.))
                            .child(self.settings_plan_card(false, cx))
                            .child(self.settings_plan_card(true, cx)),
                    )
                    // `perksContainer_hNerlt perkCardContainerSpacingSettings_yZ_lS-`.
                    .child(
                        div()
                            .parity("nitro-perks")
                            .w_full()
                            .mb(px(60.))
                            .flex()
                            .flex_col()
                            .child(section_title(dc_intl::t("RGadQR")).mb(px(32.)))
                            .child(
                                div()
                                    .mb(px(32.))
                                    .flex()
                                    .flex_col()
                                    .gap(px(16.))
                                    .children(perk_rows),
                            ),
                    )
                    .child(
                        div()
                            .parity("nitro-compare")
                            .w_full()
                            .child(self.compare_table()),
                    )
                    // `footerSpacing_yZ_lS-`.
                    .child(div().h(px(128.)))
                    // `wrapper_9n0AUP invisible_9n0AUP`: the sticky subscribe bar keeps its 72px in the flow while
                    // hidden.
                    .child(div().h(px(72.)).flex_none()),
            )
            .into_any_element()
    }

    /// The card over the hero of a subscriber (`aR` of module 886268, `container_W-mjBG`): a 13px warning glyph and
    /// the sentence naming the plan, on `--background-base-lower`, 8px of padding all round. The sentence is `xHRgU2`;
    /// for Nitro Classic, which is no longer sold, it is the longer `tYuv+T` with a link to the support article.
    fn manage_notice(
        &self,
        subscription: &Subscription,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let name = subscription.display_name()?;
        let classic = subscription.premium_type() == Some(PremiumType::Classic);
        let runs = if classic {
            dc_intl::format_runs("tYuv+T", &[])
        } else {
            dc_intl::format_runs("xHRgU2", &[("subscriptionName", name.into())])
        };
        let mut sentence = String::new();
        let mut links = Vec::new();
        let mut highlights = Vec::new();
        for (run, tag) in runs {
            let start = sentence.len();
            sentence.push_str(&run);
            if tag.as_deref() == Some("$link") {
                links.push(start..sentence.len());
                highlights.push((
                    start..sentence.len(),
                    gpui::HighlightStyle {
                        color: Some(color("--text-link").into()),
                        ..Default::default()
                    },
                ));
            }
        }
        // `tYuv+T` links the support article first, then Subscriptions; `xHRgU2` links Subscriptions only.
        let open = cx.listener(move |this, index: &usize, _, cx| {
            if classic && *index == 0 {
                // `MVz.PREMIUM_DETAILS`.
                this.follow_link(
                    "https://support.discord.com/hc/en-us/articles/115000435108",
                    "",
                    cx,
                );
            } else {
                this.settings_goto(SUBSCRIPTIONS_PAGE, None, cx);
            }
        });
        Some(
            div()
                .w_full()
                .max_w(px(1000.))
                .p(px(8.))
                .rounded(px(4.))
                .bg(solid("--background-base-lower"))
                .flex()
                .items_center()
                .child(div().flex_none().mr(px(6.)).child(icon(
                    "shop_circle_error",
                    13.,
                    "--status-warning",
                )))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .text_size(px(14.))
                        .line_height(px(18.))
                        .font_weight(FontWeight(500.))
                        .text_color(color("--text-default"))
                        .child(
                            gpui::InteractiveText::new(
                                "nitro-manage-notice",
                                gpui::StyledText::new(sentence).with_highlights(highlights),
                            )
                            .on_click(links, move |index, window, cx| open(&index, window, cx)),
                        ),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `Xq` of module 255438 in kibibytes: whole megabytes, then gigabytes to a tenth; the en-US catalog's spacing.
    #[test]
    fn upload_sizes_read_as_the_marketing_copy() {
        assert_eq!(file_size_label(50 * 1024 * 1024, false), "50MB");
        assert_eq!(file_size_label(50 * 1024 * 1024, true), "50 MB");
        assert_eq!(file_size_label(1024 * 1024 * 1024, false), "1GB");
        assert_eq!(file_size_label(1024 * 1024 * 1024, true), "1 GB");
        assert_eq!(file_size_label(500 * 1024 * 1024, false), "500MB");
    }

    /// The plan card and the table write the month through `FPybU7`, with and without spaces round the slash.
    #[test]
    fn prices_name_the_month_by_its_message() {
        assert_eq!(
            price_per_interval("TRY\u{a0}37.99"),
            ("TRY\u{a0}37.99".to_owned(), " / month".to_owned())
        );
        assert_eq!(price_slash_month("$9.99"), "$9.99/month");
    }

    /// Every line of the page is a message of the catalog: the feature lines, the perks and the table rows read the
    /// official keys, including the formatted ones that no literal en-US message matches.
    #[test]
    fn page_lines_are_catalog_messages() {
        let basic: Vec<String> = plan_features(false)
            .into_iter()
            .map(|(_, line)| line)
            .collect();
        assert_eq!(
            basic,
            [
                "50MB uploads",
                "Custom emoji anywhere",
                "Unlimited Super Reactions",
                "Special Nitro badge on your profile"
            ]
        );
        assert_eq!(plan_features(true)[0].1, "1GB uploads");
        assert_eq!(perks()[2].0, "1GB Uploads");
        assert_eq!(
            perks()[2].1,
            "Upload what you want with increased 1GB upload size."
        );
        let rows = table_rows();
        assert_eq!(rows.len(), 20);
        assert_eq!(rows[6].0, "2 Boosts + 30% off extra Boosts");
        assert_eq!(rows[17].0, "Longer messages up to 4000 characters");
        assert!(rows.iter().all(|(label, _, _)| !label.is_empty()));
        assert!(matches!(&rows[4].1, Text(size) if size == "50 MB"));
    }
}
