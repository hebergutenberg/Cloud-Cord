//! The timed-out state of a server's chat (module 699344): while the account's timeout runs and it is no administrator
//! there, `renderMessageBanner` puts `tI` in place of the whole chat form (text area, typing row and slowmode
//! notice): the `e6` banner (`spamBanner_nJXYWe`) with the clock-warning icon, "Timed Out" (`9UoK6Y`) over
//! `4ZwD5G` with its Learn More link (`MO` of module 200700, help article `DISABLE_GUILD_COMMUNICATION`), and the time
//! left counting down at its end (module 576470 with `showUnits` and `stopAtOneSec`). Above it, `tC`
//! (`container_tvVoIN`) says "You received a timeout in {guild}." until Okay; the dismissal is kept per server
//! (`GuildCommunicationDisabledDismissedGuilds`, module 264388) and cleared once the account is no longer timed out
//! there (module 696451 `V`).

use super::modal::{self, Tone};
use super::{Root, Theme, color, icon, theme};
use crate::parity::Parity;
use dc_state::{Id, permissions};
use gpui::{AnyElement, Context, FontWeight, IntoElement, div, prelude::*, px};
use std::collections::HashSet;
use std::time::Duration;

/// `hs` of module 200700: the storage key of the servers whose timeout notice was dismissed.
const DISMISSED_KEY: &str = "GuildCommunicationDisabledDismissedGuilds";
/// `getArticleURL(DISABLE_GUILD_COMMUNICATION)` (`4413305239191`, module 652215).
const TIMEOUT_ARTICLE: &str = "https://support.discord.com/hc/en-us/articles/4413305239191";
/// Module 576470's `intervalDuration`.
const TICK: Duration = Duration::from_secs(1);

const SECOND: i64 = 1000;
const MINUTE: i64 = 60 * SECOND;
const HOUR: i64 = 60 * MINUTE;
const DAY: i64 = 24 * HOUR;

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// Module 5377 `Tf(now, deadline, stopAtOneSec)` rendered by module 576470 with `showUnits`: days (left out at
/// zero), hours, minutes and seconds, each two digits wide with its unit (`QJyuxY` "d", `1LyF1h` "h", `n7dksO` "m",
/// `6m/6nM` "s"), one space apart. Within 1.2 s of the end, and after it, it holds at "00h 00m 01s".
pub(super) fn countdown(now_ms: i64, deadline_ms: i64) -> String {
    let (days, hours, minutes, seconds) = if now_ms > deadline_ms || now_ms + 1200 > deadline_ms {
        (0, 0, 0, 1)
    } else {
        let left = deadline_ms - now_ms;
        (
            left / DAY,
            left % DAY / HOUR,
            left % HOUR / MINUTE,
            left % MINUTE / SECOND,
        )
    };
    let mut parts = Vec::with_capacity(4);
    if days != 0 {
        parts.push(format!("{days:02}d"));
    }
    parts.push(format!("{hours:02}h"));
    parts.push(format!("{minutes:02}m"));
    parts.push(format!("{seconds:02}s"));
    parts.join(" ")
}

/// `--elevation-high` (`design/tokens/darker.json` vs `light.json`): `0 8px 16px` black at 0.239 on dark themes,
/// 0.161 on light.
fn elevation_high() -> gpui::BoxShadow {
    let light = theme() == Theme::Light;
    gpui::BoxShadow {
        color: gpui::hsla(0., 0., 0., if light { 0.161 } else { 0.239 }),
        offset: gpui::point(px(0.), px(8.)),
        blur_radius: px(16.),
        spread_radius: px(0.),
        inset: false,
    }
}

/// `--elevation-stroke`: a 1px black ring at 0.161 on dark themes, 0.078 on light.
fn elevation_stroke() -> gpui::BoxShadow {
    let light = theme() == Theme::Light;
    gpui::BoxShadow {
        color: gpui::hsla(0., 0., 0., if light { 0.078 } else { 0.161 }),
        offset: gpui::point(px(0.), px(0.)),
        blur_radius: px(0.),
        spread_radius: px(1.),
        inset: false,
    }
}

fn load_dismissed() -> HashSet<Id> {
    crate::storage::get(DISMISSED_KEY)
        .and_then(|value| {
            value.as_array().map(|ids| {
                ids.iter()
                    .filter_map(|id| id.as_str().and_then(|id| id.parse().ok()))
                    .collect()
            })
        })
        .unwrap_or_default()
}

fn save_dismissed(dismissed: &HashSet<Id>) {
    let mut ids: Vec<String> = dismissed.iter().map(Id::to_string).collect();
    ids.sort();
    crate::storage::set(DISMISSED_KEY, serde_json::json!(ids));
}

impl Root {
    /// The open server's timeout end while the banner replaces the chat form.
    pub(super) fn timeout_banner_until(&self) -> Option<i64> {
        let guild = self.stores.guild(self.guild?)?;
        permissions::timeout_banner_until(guild, self.stores.me()?, now_ms())
    }

    fn timeout_dismissed(&mut self) -> &mut HashSet<Id> {
        self.timeout_dismissed.get_or_insert_with(load_dismissed)
    }

    /// Before a frame: forgets the open server's dismissed notice once the account is no longer timed out there
    /// (696451 `V` resets it on the member update that clears the timeout), and keeps the countdown ticking while the
    /// banner shows. At the end the local timeout is cleared (699344 `tI`: `clearGuildMemberTimeout` a second after
    /// the countdown reaches zero), which brings the composer back.
    pub(super) fn sync_timeout_banner(&mut self, cx: &mut Context<Self>) {
        let Some(guild) = self.guild else {
            return;
        };
        if self.timeout_banner_until().is_none() {
            let timed_out = self
                .stores
                .guild(guild)
                .and_then(|known| known.my_timeout_until)
                .is_some_and(|until| until > now_ms());
            if !timed_out && self.timeout_dismissed().remove(&guild) {
                save_dismissed(self.timeout_dismissed());
            }
            return;
        }
        if self.timeout_ticking {
            return;
        }
        self.timeout_ticking = true;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(TICK).await;
                let more = this
                    .update(cx, |this, cx| {
                        let now = now_ms();
                        for known in &mut this.stores.guilds {
                            if known
                                .my_timeout_until
                                .is_some_and(|until| until + SECOND <= now)
                            {
                                known.my_timeout_until = None;
                            }
                        }
                        let more = this.timeout_banner_until().is_some();
                        this.timeout_ticking = more;
                        cx.notify();
                        more
                    })
                    .unwrap_or(false);
                if !more {
                    break;
                }
            }
        })
        .detach();
    }

    fn dismiss_timeout_notice(&mut self, guild: Id) {
        if self.timeout_dismissed().insert(guild) {
            save_dismissed(self.timeout_dismissed());
        }
    }

    /// `e6` with `tI`'s content, where the chat form would be. `.spamBanner_nJXYWe`: 12px inside, 16px from the sides
    /// and the bottom, `--radius-xs`, `--background-base-lowest` (its `box-shadow` names a shadow list as a colour,
    /// which the browser drops). The text column takes the inherited `line-height: 1` for its subtext.
    pub(super) fn timeout_composer(&self, until: i64, cx: &mut Context<Self>) -> AnyElement {
        // `4ZwD5G`: the sentence, then its `$link` run.
        let (mut before, mut link, mut after) = (String::new(), String::new(), String::new());
        for (text, tag) in dc_intl::format_runs("4ZwD5G", &[("link", TIMEOUT_ARTICLE.into())]) {
            match tag {
                Some(_) => link.push_str(&text),
                None if link.is_empty() => before.push_str(&text),
                None => after.push_str(&text),
            }
        }
        div()
            .parity("timeout-banner")
            .flex_none()
            .mx(px(16.))
            .mb(px(16.))
            .p(px(12.))
            .rounded(px(4.))
            .bg(color("--background-base-lowest"))
            .flex()
            .justify_between()
            .overflow_hidden()
            .child(
                // `.bannerTextContainer_nJXYWe.bannerContainer_yZVoTO`.
                div()
                    .flex()
                    .items_center()
                    .flex_shrink(1.)
                    .min_w(px(100.))
                    .child(
                        // `.bannerIcon_yZVoTO`: `ClockWarningIcon` (md) in `--icon-feedback-critical`, 1rem before
                        // the text.
                        icon("mod_info_clock_warning", 24., "--icon-feedback-critical").mr(px(16.)),
                    )
                    .child(
                        // `.bannerText_nJXYWe`: a column 4px apart, centred, `flex: 5 2 auto`.
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .flex_grow(5.)
                            .flex_shrink(2.)
                            .min_w(px(0.))
                            .child(
                                // `.bannerHeader_nJXYWe.bannerHeader_yZVoTO`.
                                div()
                                    .parity("timeout-banner-header")
                                    .text_size(px(16.))
                                    .line_height(px(20.))
                                    .font_weight(FontWeight(600.))
                                    .text_color(color("--text-strong"))
                                    .child(dc_intl::t("9UoK6Y")),
                            )
                            .child(
                                // `.bannerSubtext_nJXYWe`.
                                div()
                                    .parity("timeout-banner-subtext")
                                    .text_size(px(14.))
                                    .line_height(px(14.))
                                    .text_color(color("--text-default"))
                                    .child(self.text_with_link(
                                        "timeout-banner-learn-more",
                                        &before,
                                        &link,
                                        &after,
                                        cx,
                                        |_, cx| cx.open_url(TIMEOUT_ARTICLE),
                                    )),
                            ),
                    ),
            )
            .child(
                // `.actionButtons_nJXYWe` with the countdown in `body-sm/semibold`.
                div().flex().flex_none().items_center().justify_end().child(
                    div()
                        .parity("timeout-banner-countdown")
                        .text_size(px(14.))
                        .line_height(px(18.))
                        .font_weight(FontWeight(600.))
                        .text_color(color("--text-default"))
                        .child(countdown(now_ms(), until)),
                ),
            )
            .into_any_element()
    }

    /// `tC` over the chat, 84px from the bottom of `chatContent` and 16px in, until Okay
    /// (`.container_tvVoIN`: 16px inside, at most 408px wide, `--background-surface-high`, 8px corners,
    /// `--elevation-high` and `--elevation-stroke`).
    pub(super) fn timeout_notice(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let guild = self.guild?;
        self.timeout_banner_until()?;
        if self.timeout_dismissed().contains(&guild) {
            return None;
        }
        let name = self.stores.guild(guild)?.name.clone();
        let okay = modal::content_button(
            modal::button(
                "timeout-notice-okay",
                dc_intl::t("BddRzS"),
                Tone::Primary,
                move |this, _, cx| {
                    this.dismiss_timeout_notice(guild);
                    cx.notify();
                },
            ),
            cx,
        );
        Some(
            div()
                .parity("timeout-notice")
                .absolute()
                .bottom(px(84.))
                .left(px(16.))
                .max_w(px(408.))
                .p(px(16.))
                .rounded(px(8.))
                .bg(color("--background-surface-high"))
                .shadow(vec![elevation_high(), elevation_stroke()])
                .flex()
                .items_start()
                .child(
                    // `.iconContainer_tvVoIN`: 8px around the 20px icon, but no taller than 20px, so the icon runs
                    // past its bottom.
                    div()
                        .flex_none()
                        .max_h(px(20.))
                        .p(px(8.))
                        .rounded(px(8.))
                        .bg(color("--background-base-low"))
                        .child(icon(
                            "mod_info_clock_warning",
                            20.,
                            "--icon-feedback-critical",
                        )),
                )
                .child(
                    // `.header_tvVoIN`: "Timed Out" (`LIIyeE`, heading-sm/semibold, 4px above), the body in
                    // body-sm/normal, Okay 16px under it.
                    div()
                        .ml(px(16.))
                        .flex()
                        .flex_col()
                        .min_w(px(0.))
                        .child(
                            div()
                                .mb(px(4.))
                                .text_size(px(16.))
                                .line_height(px(20.))
                                .font_weight(FontWeight(600.))
                                .text_color(color("--text-strong"))
                                .child(dc_intl::t("LIIyeE")),
                        )
                        .child(
                            div()
                                .text_size(px(14.))
                                .line_height(px(18.))
                                .text_color(color("--text-default"))
                                .child(dc_intl::t!("4/6vQh", guildName = name)),
                        )
                        .child(div().mt(px(16.)).flex().child(okay)),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_countdown_shows_units_and_drops_days_at_zero() {
        let now = 1_000_000;
        assert_eq!(
            countdown(now, now + 5 * MINUTE + 9 * SECOND + 400),
            "00h 05m 09s"
        );
        assert_eq!(countdown(now, now + HOUR), "01h 00m 00s");
        assert_eq!(
            countdown(now, now + 2 * DAY + 3 * HOUR + 4 * MINUTE + 5 * SECOND),
            "02d 03h 04m 05s"
        );
        assert_eq!(countdown(now, now + 27 * DAY), "27d 00h 00m 00s");
    }

    #[test]
    fn the_countdown_stops_at_one_second() {
        let now = 1_000_000;
        assert_eq!(countdown(now, now + 1200), "00h 00m 01s");
        assert_eq!(countdown(now, now + 1201), "00h 00m 01s");
        assert_eq!(countdown(now, now + 500), "00h 00m 01s");
        assert_eq!(countdown(now, now - 5000), "00h 00m 01s");
        assert_eq!(countdown(now, now + 2 * SECOND + 1), "00h 00m 02s");
    }
}
