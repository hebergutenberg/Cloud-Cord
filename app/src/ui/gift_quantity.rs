//! The bulk gift quantity selector of the Gift Nitro step (module 814576 `K`, `B`, `W`, `V`, `Y`; discounts module
//! 742655 `YX`, `bM`, `MW`), shown for a gift link when a bulk-eligible plan is picked.

use super::{Root, color, icon};
use dc_state::premium::{self, plan_id};
use gpui::{AnyElement, Context, FontWeight, IntoElement, SharedString, div, prelude::*, px};

/// `bM`: the plans a bulk gift may be bought with.
pub(crate) fn plan_allows_bulk(plan: u64) -> bool {
    matches!(
        plan,
        plan_id::MONTH_TIER_0
            | plan_id::YEAR_TIER_0
            | plan_id::MONTH_TIER_2
            | plan_id::THREE_MONTH_TIER_2
            | plan_id::YEAR_TIER_2
    )
}

/// `MW`: a gift link (no direct recipient), a bulk-eligible plan.
pub(crate) fn shows_selector(gift: bool, has_recipient: bool, plan: Option<u64>) -> bool {
    gift && !has_recipient && plan.is_some_and(plan_allows_bulk)
}

/// `B`: the preset counts and the custom field's starting count, by the plan's interval.
pub(crate) fn presets(monthly: bool) -> (&'static [u32], u32) {
    if monthly {
        (&[1, 3, 5, 10], 20)
    } else {
        (&[1, 2, 3, 4], 5)
    }
}

/// Clamp a bulk gift quantity to Discord's 1..=50 limit.
pub(crate) fn clamp_quantity(quantity: u32) -> u32 {
    quantity.clamp(1, 50)
}

/// The discount tiers of module 742655: 5% from 5 gifts, 10% from 10, 15% from 20.
fn percent_off(quantity: u32) -> Option<i64> {
    let mut off = None;
    for (minimum, percent) in [(5, 5), (10, 10), (20, 15)] {
        if quantity < minimum {
            break;
        }
        off = Some(percent);
    }
    off
}

/// `YX(unit, quantity)`: the total and the percent off, the per-gift discount rounded half to even in minor units.
pub(crate) fn total(unit: i64, quantity: u32) -> (i64, Option<i64>) {
    let count = i64::from(quantity);
    let Some(percent) = percent_off(quantity) else {
        return (unit * count, None);
    };
    let scaled = unit * percent;
    let whole = scaled / 100;
    let doubled = scaled % 100 * 2;
    let off = if doubled < 100 {
        whole
    } else if doubled > 100 || whole % 2 != 0 {
        whole + 1
    } else {
        whole
    };
    ((unit - off) * count, Some(percent))
}

/// `H`: "Save N%" for a positive percent.
pub(crate) fn savings_label(percent: Option<i64>) -> Option<String> {
    percent
        .filter(|percent| *percent > 0)
        .map(|percent| dc_intl::format("rr3AQS", &[("percent", dc_intl::Arg::Num(percent as f64))]))
}

/// `AxON/M`: "N Gifts".
pub(crate) fn preset_label(count: u32) -> String {
    dc_intl::format(
        "AxON/M",
        &[("giftCount", dc_intl::Arg::Num(f64::from(count)))],
    )
}

fn line(text: impl Into<SharedString>, size: f32, height: f32, tint: &str) -> gpui::Div {
    div()
        .text_size(px(size))
        .line_height(px(height))
        .font_weight(FontWeight(600.))
        .text_color(color(tint))
        .child(text.into())
}

/// `.durationOption` / `.quantityOption` / `.customOption`: `--background-mod-subtle`, 8px corners, a clear 1px
/// border; selected, the toggle button's colours.
fn option_box(selected: bool) -> gpui::Div {
    div()
        .border_1()
        .rounded(px(8.))
        .cursor_pointer()
        .when(selected, |d| {
            d.bg(color("--togglebutton-background-selected"))
                .border_color(color("--togglebutton-border-selected"))
        })
        .when(!selected, |d| {
            d.bg(color("--background-mod-subtle"))
                .border_color(gpui::transparent_black())
        })
}

fn stepper_button(
    id: &'static str,
    symbol: &'static str,
    enabled: bool,
    on_click: impl Fn(&mut Root, &mut Context<Root>) + 'static,
    cx: &mut Context<Root>,
) -> AnyElement {
    div()
        .id(id)
        .size(px(28.))
        .rounded(px(6.))
        .border_1()
        .border_color(color("--input-border-default"))
        .bg(color("--input-background-default"))
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(14.))
        .font_weight(FontWeight(700.))
        .text_color(color(if enabled { "--text-strong" } else { "--text-muted" }))
        .when(!enabled, |d| d.opacity(0.45).cursor_not_allowed())
        .when(enabled, |d| {
            d.cursor_pointer()
                .hover(|s| s.bg(color("--background-mod-normal")))
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    on_click(this, cx);
                }))
        })
        .child(symbol)
        .into_any_element()
}

impl Root {
    /// The count the purchase is for when the selector shows (the picked one, else 1); `None` otherwise.
    pub(super) fn gift_quantity(&self) -> Option<u32> {
        let purchase = self.nitro.purchase.as_ref()?;
        let plan = premium::find_plan(&self.nitro.plans, purchase.sku, purchase.yearly)?;
        let shown = shows_selector(purchase.gift, purchase.direct_gift, Some(plan.id));
        shown.then_some(clamp_quantity(purchase.extra.gift_quantity))
    }

    /// `K`: the duration rows and the quantity presets with the custom count stepper, `None` when it does not show.
    pub(super) fn gift_quantity_selector(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let quantity = self.gift_quantity()?;
        let purchase = self.nitro.purchase.as_ref()?;
        let (sku, yearly, custom) = (
            purchase.sku,
            purchase.yearly,
            purchase.extra.gift_quantity_custom,
        );
        let unit = self.plan_price_for(sku, yearly, true)?;
        let (preset_counts, default_custom) = presets(!yearly);
        let custom_count = if custom { quantity } else { default_custom };
        let mut durations = div().flex().flex_col().gap(px(8.));
        for row_yearly in [true, false] {
            let label = if row_yearly {
                dc_intl::format("IfYQVC", &[("years", dc_intl::Arg::Num(1.))])
            } else {
                dc_intl::format("erUSmA", &[("months", dc_intl::Arg::Num(1.))])
            };
            durations = durations.child(
                option_box(row_yearly == yearly)
                    .id(SharedString::from(format!("gift-duration-{row_yearly}")))
                    .h(px(44.))
                    .p(px(12.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(line(label, 14., 18., "--text-default"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(purchase) = this.nitro.purchase.as_mut() {
                            purchase.yearly = row_yearly;
                        }
                        cx.notify();
                    })),
            );
        }
        let mut rows: Vec<(String, bool, String, u32, bool)> = preset_counts
            .iter()
            .map(|count| {
                (
                    format!("gift-quantity-{count}"),
                    !custom && quantity == *count,
                    preset_label(*count),
                    *count,
                    false,
                )
            })
            .collect();
        rows.push((
            "gift-quantity-custom".to_owned(),
            custom,
            dc_intl::t("jhNRIe").to_owned(),
            custom_count,
            true,
        ));
        let mut quantities = div().flex().flex_col().gap(px(8.));
        for (id, selected, label, count, is_custom) in rows {
            let (amount, percent) = total(unit.amount, count);
            let tint = if selected {
                "--text-strong"
            } else {
                "--text-default"
            };
            // `.artTile` (or the custom count's field with +/- stepper controls).
            let lead = if is_custom {
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .child(stepper_button(
                        "gift-quantity-dec",
                        "-",
                        count > 1,
                        move |this, cx| {
                            if let Some(purchase) = this.nitro.purchase.as_mut() {
                                purchase.extra.gift_quantity = clamp_quantity(count.saturating_sub(1));
                                purchase.extra.gift_quantity_custom = true;
                            }
                            cx.notify();
                        },
                        cx,
                    ))
                    .child(
                        div()
                            .flex_none()
                            .size(px(40.))
                            .rounded(px(8.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .border_1()
                            .border_color(color("--input-border-default"))
                            .bg(color("--input-background-default"))
                            .text_size(px(16.))
                            .line_height(px(20.))
                            .text_color(color("--text-default"))
                            .child(count.to_string()),
                    )
                    .child(stepper_button(
                        "gift-quantity-inc",
                        "+",
                        count < 50,
                        move |this, cx| {
                            if let Some(purchase) = this.nitro.purchase.as_mut() {
                                purchase.extra.gift_quantity = clamp_quantity(count + 1);
                                purchase.extra.gift_quantity_custom = true;
                            }
                            cx.notify();
                        },
                        cx,
                    ))
            } else {
                div()
                    .flex_none()
                    .size(px(40.))
                    .rounded(px(8.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(color("--background-mod-strong"))
                    .child(icon("nitro_wheel", 16., "--icon-strong"))
            };
            quantities = quantities.child(
                option_box(selected)
                    .id(SharedString::from(id))
                    .p(px(4.))
                    .pr(px(12.))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(lead)
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .flex()
                            .flex_wrap()
                            .gap(px(8.))
                            .child(line(label, 14., 18., tint))
                            .children(
                                savings_label(percent)
                                    .map(|save| line(save, 12., 16., "--text-feedback-positive")),
                            ),
                    )
                    .child(line(
                        premium::format_currency(amount, unit.exponent, &unit.currency),
                        14.,
                        18.,
                        tint,
                    ))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(purchase) = this.nitro.purchase.as_mut() {
                            purchase.extra.gift_quantity = clamp_quantity(count);
                            purchase.extra.gift_quantity_custom = is_custom;
                        }
                        cx.notify();
                    })),
            );
        }
        let group = |label: &'static str, body: gpui::Div| {
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(line(dc_intl::t(label), 14., 18., "--text-strong"))
                .child(body)
        };
        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(24.))
                .pb(px(12.))
                .child(group("UWycjR", durations))
                .child(group("H3pTAa", quantities))
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_selector_shows_for_bulk_plans_without_a_recipient() {
        assert!(shows_selector(true, false, Some(plan_id::YEAR_TIER_2)));
        assert!(!shows_selector(true, true, Some(plan_id::YEAR_TIER_2)));
        assert!(!shows_selector(false, false, Some(plan_id::YEAR_TIER_2)));
        assert!(!shows_selector(true, false, Some(plan_id::MONTH_TIER_1)));
        assert_eq!(presets(true), (&[1, 3, 5, 10][..], 20));
        assert_eq!(presets(false), (&[1, 2, 3, 4][..], 5));
        assert_eq!(clamp_quantity(0), 1);
        assert_eq!(clamp_quantity(12), 12);
        assert_eq!(clamp_quantity(99), 50);
    }

    #[test]
    fn totals_follow_module_742655() {
        assert_eq!(total(999, 4), (3996, None));
        // 5% of 999 is 49.95: 50 off each.
        assert_eq!(total(999, 5), (949 * 5, Some(5)));
        // 10% of 999 is 99.9: 100 off each.
        assert_eq!(total(999, 10), (899 * 10, Some(10)));
        // 15% of 9999 is 1499.85: 1500 off each.
        assert_eq!(total(9999, 20), (8499 * 20, Some(15)));
        // Exactly half rounds to even: 5% of 10 is 0.5 -> 0, 5% of 30 is 1.5 -> 2.
        assert_eq!(total(10, 5), (50, Some(5)));
        assert_eq!(total(30, 5), (28 * 5, Some(5)));
    }

    #[test]
    fn labels_resolve() {
        assert_eq!(savings_label(Some(10)).as_deref(), Some("Save 10%"));
        assert_eq!(savings_label(None), None);
        assert_eq!(preset_label(1), "1 Gift");
        assert_eq!(preset_label(3), "3 Gifts");
        assert_eq!(dc_intl::t("UWycjR"), "Select duration");
        assert_eq!(dc_intl::t("H3pTAa"), "Select quantity");
        assert_eq!(dc_intl::t("jhNRIe"), "Custom Quantity");
    }
}
