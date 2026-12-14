//! The editor's Wishlist tab: module 927071's wishlist section for the account's own profile. With no hearted items
//! the empty state ("No hearts yet" and the Shop button, `o6`), then the suggestions panel (`oY`): a 4 column grid of
//! 90px product tiles (the Nitro takeover first, then the recommended skus that are not hearted).
//! Measured in `design/dom/settings/profile-editor-wishlist-tab-darker-cozy.json`.

use super::{FETCH_PREFIX, text};
use crate::ui::tooltip::{Side, Tip};
use crate::ui::{Root, color, icon};
use gpui::{AnyElement, Context, Div, IntoElement, SharedString, Window, div, prelude::*, px, rgba};
use serde_json::Value;

pub(super) const NITRO_TIER_2_SKU: &str = "521847234246082599";

/// Whether the suggestions header shows a dismiss (`×`) button (module 927071: shown once >= 3 items are hearted).
pub(super) fn shows_suggestions_dismiss(hearted_count: usize, dismissed: bool) -> bool {
    hearted_count >= 3 && !dismissed
}

/// `USER_WISHLIST_RECOMMENDATIONS` with the application ids the tab passes: the collectibles shop's own application
/// (`FYj` of module 652215) and this user.
pub(super) fn gifts_route(user: u64) -> String {
    format!(
        "/wishlist/gift-recommendations?application_ids=1096190356233670716&user_ids={user}&max_recommendations=15&localize=true"
    )
}

/// The skus of a wishlist answer, in the order the server listed them.
pub(super) fn wishlist_skus(body: &Value) -> Vec<String> {
    body["wishlist_items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| item["sku"]["id"].as_str().map(str::to_owned))
        .collect()
}

/// The skus of the recommendations answer.
pub(super) fn gift_skus(body: &Value) -> Vec<String> {
    body["skus"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|sku| sku["id"].as_str().map(str::to_owned))
        .collect()
}

/// The grid's skus: the Nitro takeover (an empty sku) first, then the recommendations that are not hearted, at most
/// eight in all.
pub(super) fn suggested(gifts: &[String], hearted: &[String], takeover: bool) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    if takeover {
        out.push(String::new());
    }
    out.extend(gifts.iter().filter(|sku| !hearted.contains(sku)).cloned());
    out.truncate(8);
    out
}

impl Root {
    /// The answers of the wishlist reads: the products to load.
    pub(super) fn profile_editor_wishlist_fetched(&mut self, what: &str) {
        let key = format!("{FETCH_PREFIX}{what}");
        let Some(body) = self.fetched.get(&key).cloned() else {
            return;
        };
        match what {
            "wishlistprofile" => {
                if let Some(id) = crate::ui::shop::data::wishlist_ids(&body)
                    .into_iter()
                    .next()
                {
                    let _ = self.requests.send(crate::net::Request::Fetch {
                        key: format!("{FETCH_PREFIX}wishlist"),
                        route: crate::ui::shop::data::wishlist_route(&id),
                    });
                }
            }
            "wishlist" => {
                self.shop_take_wishlist(&body);
                self.editor_wishlist_need(&wishlist_skus(&body));
            }
            "gifts" => self.editor_wishlist_need(&gift_skus(&body)),
            _ => {}
        }
    }

    fn editor_wishlist_hearted(&self) -> Vec<String> {
        if !self.shop.wishlist_order.is_empty() || !self.shop.wishlist.is_empty() {
            let mut ordered: Vec<String> = self
                .shop
                .wishlist_order
                .iter()
                .filter(|sku| self.shop.wishlist.contains(*sku))
                .cloned()
                .collect();
            for sku in &self.shop.wishlist {
                if !ordered.contains(sku) {
                    ordered.push(sku.clone());
                }
            }
            ordered
        } else {
            self.fetched
                .get(&format!("{FETCH_PREFIX}wishlist"))
                .map(wishlist_skus)
                .unwrap_or_default()
        }
    }

    fn wishlist_heart_overlay(
        &self,
        id_prefix: &str,
        group_name: SharedString,
        sku: String,
        wished: bool,
        tip_key: &'static str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tip = if tip_key == "1YLUuN" {
            Tip::text(dc_intl::t!("1YLUuN"), Side::Top)
        } else if tip_key == "Hcgz2S" {
            Tip::text(dc_intl::t!("Hcgz2S"), Side::Top)
        } else {
            Tip::text(dc_intl::t!("19b82d"), Side::Top)
        };
        let target_sku = sku.clone();
        let button = div()
            .id(SharedString::from(format!("{id_prefix}-heart-{sku}")))
            .size(px(26.))
            .rounded_full()
            .bg(color("--background-surface-highest"))
            .border_1()
            .border_color(color("--border-subtle"))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .invisible()
            .group_hover(group_name, |s| s.visible())
            .child(icon(
                "shop_heart_16",
                16.,
                if wished {
                    "--text-feedback-critical"
                } else {
                    "--text-strong"
                },
            ))
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.shop_toggle_wishlist(&target_sku, cx);
            }));
        div()
            .absolute()
            .top(px(6.))
            .right(px(6.))
            .child(self.with_tip(format!("{id_prefix}-heart-tip-{sku}"), tip, button, cx))
            .into_any_element()
    }

    fn profile_editor_hearted_tile(
        &mut self,
        sku: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let art = if sku == NITRO_TIER_2_SKU {
            Some(
                div()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon("settings_nitro", 48., "--text-strong"))
                    .into_any_element(),
            )
        } else {
            self.editor_wishlist_preview(sku, 133., window, cx)
        };
        let group_name = SharedString::from(format!("profile-editor-wishlist-hearted-{sku}"));
        let heart = self.wishlist_heart_overlay(
            "pe-wl-h",
            group_name.clone(),
            sku.to_owned(),
            true,
            "19b82d",
            cx,
        );
        div()
            .id(group_name.clone())
            .group(group_name)
            .relative()
            .size(px(133.))
            .flex_none()
            .rounded(px(8.))
            .overflow_hidden()
            .bg(color("--user-profile-overlay-background"))
            .children(art)
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(rgba(0x97979f1f)),
            )
            .child(heart)
    }

    fn profile_editor_tile(
        &mut self,
        sku: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let is_nitro = sku.is_empty();
        let target_sku = if is_nitro { NITRO_TIER_2_SKU } else { sku };
        let tip_key = if is_nitro { "1YLUuN" } else { "Hcgz2S" };
        let art = if is_nitro {
            Some(
                div()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon("settings_nitro", 40., "--text-strong"))
                    .into_any_element(),
            )
        } else {
            self.editor_wishlist_preview(sku, 90., window, cx)
        };
        let group_name = SharedString::from(format!("profile-editor-wishlist-suggest-{target_sku}"));
        let heart = self.wishlist_heart_overlay(
            "pe-wl-s",
            group_name.clone(),
            target_sku.to_owned(),
            false,
            tip_key,
            cx,
        );
        div()
            .id(group_name.clone())
            .group(group_name)
            .relative()
            .size(px(90.))
            .flex_none()
            .rounded(px(8.))
            .overflow_hidden()
            .bg(color("--user-profile-overlay-background"))
            .children(art)
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(rgba(0x97979f1f)),
            )
            .child(heart)
    }

    /// The tab's content.
    pub(super) fn profile_editor_wishlist_tab(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let hearted = self.editor_wishlist_hearted();
        let gifts = self
            .fetched
            .get(&format!("{FETCH_PREFIX}gifts"))
            .map(gift_skus)
            .unwrap_or_default();
        let dismissed = self
            .profile_editor
            .as_ref()
            .is_some_and(|open| open.wishlist_suggestions_dismissed);
        let takeover = !hearted.iter().any(|sku| sku == NITRO_TIER_2_SKU);
        let items = suggested(&gifts, &hearted, takeover);

        let mut hearted_rows: Vec<Vec<gpui::Stateful<Div>>> = Vec::new();
        for sku in &hearted {
            let tile = self.profile_editor_hearted_tile(sku, window, cx);
            match hearted_rows.last_mut() {
                Some(row) if row.len() < 3 => row.push(tile),
                _ => hearted_rows.push(vec![tile]),
            }
        }
        let hearted_grid = (!hearted_rows.is_empty()).then(|| {
            div().w(px(413.)).flex().flex_col().gap(px(7.)).children(
                hearted_rows
                    .into_iter()
                    .map(|row| div().flex().gap(px(7.)).children(row)),
            )
        });

        let mut rows: Vec<Vec<gpui::Stateful<Div>>> = Vec::new();
        for sku in &items {
            let tile = self.profile_editor_tile(sku, window, cx);
            match rows.last_mut() {
                Some(row) if row.len() < 4 => row.push(tile),
                _ => rows.push(vec![tile]),
            }
        }
        let empty = hearted.is_empty().then(|| {
            div()
                .w(px(413.))
                .h(px(268.))
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(24.))
                .child(
                    div()
                        .w(px(328.))
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(8.))
                        .child(text(
                            dc_intl::tr("No hearts yet \u{1F494}"),
                            16.,
                            20.,
                            500.,
                            "--text-strong",
                        ))
                        .child(
                            div()
                                .text_center()
                                .text_size(px(14.))
                                .line_height(px(18.))
                                .text_color(color("--text-default"))
                                .child(dc_intl::tr(
                                    "Browse the Shop and heart the items you love to add them here.",
                                )),
                        ),
                )
                .child(
                    div()
                        .id("profile-editor-wishlist-shop")
                        .h(px(32.))
                        .px(px(12.))
                        .rounded(px(8.))
                        .border_1()
                        .border_color(rgba(0xffffff14))
                        .bg(color("--control-primary-background-default"))
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .cursor_pointer()
                        .child(icon("shop", 16., "--white"))
                        .child(text(
                            dc_intl::tr("Explore the Shop"),
                            14.,
                            18.,
                            500.,
                            "--white",
                        ))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.profile_editor = None;
                            this.close_settings(cx);
                            this.open_shop(cx);
                        })),
                )
        });
        let show_dismiss = shows_suggestions_dismiss(hearted.len(), dismissed);
        let suggestions = (!dismissed && !rows.is_empty()).then(|| {
            div()
                .mt(px(32.))
                .w(px(413.))
                .p(px(16.))
                .rounded(px(16.))
                .border_1()
                .border_color(rgba(0x97979f0a))
                .bg(color("--user-profile-overlay-background"))
                .flex()
                .flex_col()
                .gap(px(16.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(text(
                            dc_intl::tr("Suggested items for you"),
                            12.,
                            16.,
                            400.,
                            "--text-subtle",
                        ))
                        .when(show_dismiss, |header| {
                            header.child(
                                div()
                                    .id("profile-editor-wishlist-dismiss")
                                    .size(px(20.))
                                    .rounded(px(4.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(color("--interactive-background-hover")))
                                    .child(icon("modal_close", 14., "--interactive-icon-default"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if let Some(open) = this.profile_editor.as_mut() {
                                            open.wishlist_suggestions_dismissed = true;
                                        }
                                        cx.notify();
                                    })),
                            )
                        }),
                )
                .child(
                    div().flex().flex_col().gap(px(10.)).children(
                        rows.into_iter()
                            .map(|row| div().flex().gap(px(10.)).children(row)),
                    ),
                )
        });
        div()
            .flex()
            .flex_col()
            .children(empty)
            .children(hearted_grid)
            .children(suggestions)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wishlist_suggestions_and_dismiss_threshold() {
        assert_eq!(NITRO_TIER_2_SKU, "521847234246082599");

        let gifts = vec![
            "sku1".to_owned(),
            "sku2".to_owned(),
            "sku3".to_owned(),
            "sku4".to_owned(),
        ];
        let hearted = vec!["sku2".to_owned(), NITRO_TIER_2_SKU.to_owned()];
        // Already hearted Nitro SKU disables the empty-SKU takeover tile; hearted gifts are omitted.
        assert_eq!(suggested(&gifts, &hearted, false), vec!["sku1", "sku3", "sku4"]);
        assert_eq!(
            suggested(&gifts, &["sku2".to_owned()], true),
            vec!["", "sku1", "sku3", "sku4"]
        );

        assert!(!shows_suggestions_dismiss(0, false));
        assert!(!shows_suggestions_dismiss(2, false));
        assert!(shows_suggestions_dismiss(3, false));
        assert!(!shows_suggestions_dismiss(3, true));
        assert_eq!(dc_intl::t!("1YLUuN"), "Add Nitro to your Wishlist");
        assert_eq!(dc_intl::t!("Hcgz2S"), "Add to your Wishlist");
        assert_eq!(dc_intl::t!("19b82d"), "Remove from your Wishlist");
    }
}
