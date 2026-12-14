//! The links under the version line at the foot of the User Settings sidebar (`e2` of module 276530): Privacy Policy
//! and Terms of Service are `Anchor`s (module 28863) to `PRIVACY` and `TERMS` of module 652215, and More opens
//! `settings-footer-more-menu` above itself (`position: "top", align: "center", spacing: 0`) with What's New,
//! Acknowledgements and Support.

use super::super::context_menu::{Act, Entry, Row};
use crate::ui::Root;
use gpui::Context;

/// `PRIVACY` of module 652215 (`${MARKETING_ENDPOINT}/privacy`).
pub(in crate::ui) const PRIVACY_URL: &str = "https://discord.com/privacy";
/// `TERMS` of module 652215 (`${MARKETING_ENDPOINT}/terms`).
pub(in crate::ui) const TERMS_URL: &str = "https://discord.com/terms";
/// `ACKNOWLEDGEMENTS` of module 652215 (`${MARKETING_ENDPOINT}/acknowledgements`).
pub(in crate::ui) const ACKNOWLEDGEMENTS_URL: &str = "https://discord.com/acknowledgements";
/// `C` of module 975571: `https://` + `support.discord.com` (module 818348).
pub(in crate::ui) const SUPPORT_URL: &str = "https://support.discord.com";

/// The rows of `settings-footer-more-menu` (`e1` of module 276530), in order: `changelog` "What's New" (`LRmNAl`),
/// `acknowledgements` (`0nUKy3`) and `support` (`Yl/Riu`).
pub(in crate::ui) fn more_menu_items() -> Vec<Entry> {
    vec![
        Entry::Row(Row::new(Act::FooterChangelog, dc_intl::t("LRmNAl"))),
        Entry::Row(Row::new(Act::FooterAcknowledgements, dc_intl::t("0nUKy3"))),
        Entry::Row(Row::new(Act::FooterSupport, dc_intl::t("Yl/Riu"))),
    ]
}

/// Where a row of the More menu goes in the browser; `None` for What's New, which opens its modal.
pub(in crate::ui) fn more_menu_url(act: Act) -> Option<&'static str> {
    match act {
        Act::FooterAcknowledgements => Some(ACKNOWLEDGEMENTS_URL),
        Act::FooterSupport => Some(SUPPORT_URL),
        _ => None,
    }
}

impl Root {
    /// A row of the More menu: `(0,eU.j)(!0)` opens the changelog even when it was seen; the other two go through
    /// module 975807, which finds no in-app handler for these addresses and calls `window.open`.
    pub(in crate::ui) fn run_footer_more(&mut self, act: Act, cx: &mut Context<Self>) {
        if act == Act::FooterChangelog {
            self.open_changelog_modal(cx);
        } else if let Some(url) = more_menu_url(act) {
            self.settings_open_url(url, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn footer_links_point_at_the_marketing_and_support_pages() {
        assert_eq!(PRIVACY_URL, "https://discord.com/privacy");
        assert_eq!(TERMS_URL, "https://discord.com/terms");
        assert_eq!(more_menu_url(Act::FooterChangelog), None);
        assert_eq!(
            more_menu_url(Act::FooterAcknowledgements),
            Some("https://discord.com/acknowledgements")
        );
        assert_eq!(
            more_menu_url(Act::FooterSupport),
            Some("https://support.discord.com")
        );
        // Every one is a Discord host, so none of them asks with "Leaving Discord".
        for url in [PRIVACY_URL, TERMS_URL, ACKNOWLEDGEMENTS_URL, SUPPORT_URL] {
            assert!(crate::ui::links::is_trusted_domain(url), "{url}");
        }
    }

    #[test]
    fn more_menu_lists_whats_new_acknowledgements_and_support() {
        let rows: Vec<(Act, String)> = more_menu_items()
            .into_iter()
            .map(|entry| match entry {
                Entry::Row(row) => (row.act, row.label),
                _ => panic!("the More menu has only rows"),
            })
            .collect();
        assert_eq!(
            rows,
            vec![
                (Act::FooterChangelog, "What's New".to_owned()),
                (Act::FooterAcknowledgements, "Acknowledgements".to_owned()),
                (Act::FooterSupport, "Support".to_owned()),
            ]
        );
    }
}
