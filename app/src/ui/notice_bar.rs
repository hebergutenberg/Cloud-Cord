//! The notice bar under the title bar (`notice_Q02kKo`, stylesheet 685143; the component is module 417098, the notices
//! and their order are the table of module 596339).
//!
//! The official notice store shows the first notice type, in the table's order, whose predicate holds and that was
//! not dismissed. This client has two of those notices so far:
//!
//! - `VOICE_DISABLED`, "Your voice has been disconnected because you connected at another location.", whose predicate
//!   is `getRemoteDisconnectVoiceChannelId() != null` (`RTCConnectionStore`, module 495867). Its bar is `WARNING`, its
//!   button is Reconnect (`vD60Pv`), which selects that voice channel again, and its close button clears the channel
//!   (`clearRemoteDisconnectVoiceChannelId`).
//! - `BLOCK_USER_FEEDBACK_NAGBAR`, "How is blocking users on Discord working for you?", whose predicate is `Cm` of
//!   module 813393 (someone the account blocked between a week and 30 days ago) and that shows in one session of ten
//!   (`sampleRate: .1`). Its bar is `BRAND`; "Give feedback" opens the block survey (module 307750) and, like the
//!   close button, dismisses it for 180 days (`hideNagbarBlockUserFeedbackNotice-untilAtLeast`).

use super::{Root, color, icon};
use dc_state::Id;
use gpui::{AnyElement, Context, FontWeight, IntoElement, div, prelude::*, px};
use std::cell::Cell;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

/// `cF[BLOCK_USER_FEEDBACK_NAGBAR]` of module 596339: the local storage key of its dismissal.
const BLOCK_FEEDBACK_KEY: &str = "hideNagbarBlockUserFeedbackNotice";
const WEEK_MS: i64 = 7 * 86_400_000;
const DAYS_30_MS: i64 = 30 * 86_400_000;
/// `dismissUntil`: 180 days on.
const BLOCK_FEEDBACK_DISMISS_DAYS: i64 = 180;
/// How long the predicate's answer is kept before the relationships are read again (the bar is drawn every frame).
const PREDICATE_TTL: Duration = Duration::from_secs(30);

thread_local! {
    static BLOCK_PREDICATE: Cell<Option<(Instant, bool)>> = const { Cell::new(None) };
}

/// `cH[type] = Math.random() <= sampleRate`, once per session.
fn block_feedback_sampled() -> bool {
    static SAMPLED: OnceLock<bool> = OnceLock::new();
    #[cfg(feature = "capture")]
    if SAMPLE_FORCED.get().is_some() {
        return true;
    }
    *SAMPLED.get_or_init(|| rand::random::<f64>() <= 0.1)
}

/// Capture only: the harness put this session in the sample.
#[cfg(feature = "capture")]
static SAMPLE_FORCED: OnceLock<()> = OnceLock::new();

/// `Cm` of module 813393: a blocked person whose relationship began more than a week and less than 30 days ago.
pub(super) fn recently_blocked<'a>(
    blocked_since: impl IntoIterator<Item = &'a str>,
    now_ms: i64,
) -> bool {
    blocked_since.into_iter().any(|since| {
        chrono::DateTime::parse_from_rfc3339(since).is_ok_and(|since| {
            let age = now_ms - since.timestamp_millis();
            age > WEEK_MS && age < DAYS_30_MS
        })
    })
}

/// `cz` for a notice with an `untilAtLeast` date: dismissed while that date is ahead.
fn block_feedback_dismissed(now: chrono::DateTime<chrono::Utc>) -> bool {
    crate::storage::get(&format!("{BLOCK_FEEDBACK_KEY}-untilAtLeast"))
        .and_then(|until| {
            until
                .as_str()
                .and_then(|text| chrono::DateTime::parse_from_rfc3339(text).ok())
        })
        .is_some_and(|until| until > now)
}

/// `streamer_mode_notice_shown`: enabled and not dismissed by the user's X click.
pub(super) fn streamer_mode_notice_shown(enabled: bool, dismissed: bool) -> bool {
    enabled && !dismissed
}

/// `PENDING_MEMBER` top notice predicate: selected guild requires membership screening without onboarding.
pub(super) fn pending_member_notice_guild(
    guild: Option<&dc_state::Guild>,
    onboarding_active: bool,
) -> Option<Id> {
    let guild = guild?;
    let has = |feature: &str| guild.features.iter().any(|known| known == feature);
    (guild.my_pending
        && has("MEMBER_VERIFICATION_GATE_ENABLED")
        && !has("GUILD_ONBOARDING")
        && !onboarding_active)
        .then_some(guild.id)
}

/// The notice types this client shows, in the order of the table in module 596339 (`H.kqX`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Notice {
    /// Gateway connection lost / offline with live retry countdown and immediate retry action.
    Offline,
    /// `VOICE_DISABLED`: the voice call was taken over by another session of this account; (guild, channel).
    VoiceDisabled(Id, Id),
    /// Discover server preview mode (`isLurking`): Back to Discover + preview notice + Join server button.
    LurkingGuild(Id),
    /// `PREMIUM_UNCANCEL`: a canceled Nitro subscription ending within 7 days (modules 596339 & 174705).
    PremiumUncancel(i64, dc_state::premium::PremiumType),
    /// `GIFT_PROMOTION_REMINDER` (module 823901): gradient nagbar with 20px gift icon, promo body,
    /// `"Check it out"` (`RzWDqY`) CTA opening Nitro gift flow, and `X` dismiss (`WAI6xu`).
    GiftPromotionReminder(String),
    /// `PENDING_MEMBER`: 40px top blurple (or critical when rejected) screening notice bar without close `X`.
    PendingMember(Id),
    /// `STREAMER_MODE` (module 596339): purple banner while Streamer Mode is enabled with "Disable" and dismiss.
    StreamerMode,
    /// `BLOCK_USER_FEEDBACK_NAGBAR`.
    BlockFeedback,
}

/// `getRemoteDisconnectVoiceChannelId` and the notices it drives.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct State {
    /// The voice channel (and its guild, 0 for a DM) that another session took the call from.
    pub remote_disconnect: Option<(Id, Id)>,
    /// User clicked the X button on the `STREAMER_MODE` notice banner until Streamer Mode changes again.
    pub streamer_dismissed: bool,
    /// Capture/demo override for `PREMIUM_UNCANCEL` (days_left, premium_type).
    pub uncancel_demo: Option<(i64, dc_state::premium::PremiumType)>,
    /// Active Gift Promotion Reminder nagbar body (module 823901), cleared when dismissed.
    pub gift_promo_body: Option<String>,
    /// Next scheduled gateway reconnect instant when offline / disconnected (`None` while connected).
    pub reconnect_at: Option<Instant>,
    /// True after the user clicked "Retry now" until the gateway either connects or schedules the next backoff.
    pub retrying_now: bool,
    /// Generation counter so at most one 1-second countdown tick task stays alive while offline.
    pub reconnect_tick_gen: u64,
}

/// Plain-language status for the offline banner and connecting splash countdown.
pub(super) fn offline_status_text(
    reconnect_at: Instant,
    now: Instant,
    retrying_now: bool,
) -> String {
    if retrying_now {
        return "Reconnecting to Discord\u{2026}".to_owned();
    }
    let remaining = reconnect_at.saturating_duration_since(now);
    let secs = remaining.as_secs() + u64::from(remaining.subsec_nanos() > 0);
    if secs == 0 {
        "No internet connection \u{2014} reconnecting\u{2026}".to_owned()
    } else {
        format!("No internet connection \u{2014} reconnecting in {secs}s\u{2026}")
    }
}

impl State {
    /// The notice shown now: the first whose predicate holds.
    pub(super) fn shown(&self) -> Option<Notice> {
        self.remote_disconnect
            .map(|(guild, channel)| Notice::VoiceDisabled(guild, channel))
    }

    /// `VOICE_STATE_UPDATES` with another session of this account took the call: `S = i.channelId`.
    pub(super) fn voice_taken(&mut self, guild: Id, channel: Id) {
        self.remote_disconnect = Some((guild, channel));
    }

    /// A new connection of this session (`S = null` in module 495867), `CLEAR_REMOTE_DISCONNECT_VOICE_CHANNEL_ID` or
    /// `CONNECTION_OPEN`.
    pub(super) fn clear(&mut self) {
        self.remote_disconnect = None;
    }
}

impl Root {
    /// The notice shown now, prioritized per module 596339 (`PendingMember` after `GiftPromotionReminder`, before `StreamerMode`).
    pub(super) fn shown_notice(&self) -> Option<Notice> {
        if self.vv.notices.reconnect_at.is_some() && !self.splash_active() {
            return Some(Notice::Offline);
        }
        if let Some(notice) = self.vv.notices.shown() {
            return Some(notice);
        }
        if let Some(guild) = self.guild
            && self.is_lurking_guild(guild)
        {
            return Some(Notice::LurkingGuild(guild));
        }
        if let Some((days_left, tier)) = self.vv.notices.uncancel_demo {
            return Some(Notice::PremiumUncancel(days_left, tier));
        }
        if let Some((days_left, tier)) = self.premium_uncancel_holds() {
            return Some(Notice::PremiumUncancel(days_left, tier));
        }
        if let Some(body) = self.vv.notices.gift_promo_body.clone() {
            return Some(Notice::GiftPromotionReminder(body));
        }
        if let Some(guild) =
            pending_member_notice_guild(self.current_guild(), self.onboarding_flow_active())
        {
            return Some(Notice::PendingMember(guild));
        }
        if streamer_mode_notice_shown(self.streamer_mode_enabled(), self.vv.notices.streamer_dismissed)
        {
            return Some(Notice::StreamerMode);
        }
        self.block_feedback_holds().then_some(Notice::BlockFeedback)
    }

    /// Height in pixels reserved by the active notice bar (40px for `view_as_role` and `PendingMember`, 36px otherwise).
    pub(super) fn notice_bar_height(&self, cx: &mut Context<Self>) -> f32 {
        if self.plugin_notice_bar(cx).is_some() {
            return 36.;
        }
        if self.view_as_role_bar(cx).is_some() {
            return 40.;
        }
        match self.shown_notice() {
            Some(Notice::PendingMember(_)) => 40.,
            Some(_) => 36.,
            None => 0.,
        }
    }

    /// `PREMIUM_UNCANCEL` predicate (modules 596339 & 174705): fast-path `None` when no subscription is loaded.
    fn premium_uncancel_holds(&self) -> Option<(i64, dc_state::premium::PremiumType)> {
        let sub = self.premium_subscription()?;
        let now = chrono::Utc::now();
        let days_left = super::premium_uncancel::uncancel_days_left(&sub, now)?;
        if super::premium_uncancel::is_notice_dismissed(now) {
            return None;
        }
        let tier =
            dc_state::premium::plan_premium_type(sub.plan_id).unwrap_or_else(|| self.premium());
        Some((days_left, tier))
    }

    /// `BLOCK_USER_FEEDBACK_NAGBAR`'s predicate, not dismissed, in a sampled session.
    fn block_feedback_holds(&self) -> bool {
        let now = Instant::now();
        let cached = BLOCK_PREDICATE.with(|cell| {
            cell.get()
                .filter(|(at, _)| now.duration_since(*at) < PREDICATE_TTL)
        });
        let holds = match cached {
            Some((_, holds)) => holds,
            None => {
                let blocked = self
                    .stores
                    .relationships
                    .iter()
                    .filter(|(_, kind)| **kind == 2)
                    .filter_map(|(user, _)| self.stores.relationship_since.get(user))
                    .map(String::as_str);
                let holds = recently_blocked(blocked, chrono::Utc::now().timestamp_millis());
                BLOCK_PREDICATE.with(|cell| cell.set(Some((now, holds))));
                holds
            }
        };
        holds && !block_feedback_dismissed(chrono::Utc::now()) && block_feedback_sampled()
    }

    /// `oT.w(dismissUntil)`: `NOTICE_DISMISS` with `untilAtLeast` 180 days on.
    fn dismiss_block_feedback(&mut self) {
        let until = chrono::Utc::now() + chrono::Duration::days(BLOCK_FEEDBACK_DISMISS_DAYS);
        crate::storage::set(BLOCK_FEEDBACK_KEY, serde_json::json!(true));
        crate::storage::set(
            &format!("{BLOCK_FEEDBACK_KEY}-untilAtLeast"),
            serde_json::json!(until.to_rfc3339_opts(chrono::SecondsFormat::Millis, true)),
        );
    }

    /// The bar, when a notice holds.
    pub(super) fn notice_bar(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        // Not in the pinned client: a plugin's `GENERIC` notice, first in the table (`plugin_hooks/plugin_notifications.rs`).
        if let Some(bar) = self.plugin_notice_bar(cx) {
            return Some(bar);
        }
        // `VIEWING_ROLES` comes before `VOICE_DISABLED` in the table (`ui/view_as_role.rs`).
        if let Some(bar) = self.view_as_role_bar(cx) {
            return Some(bar);
        }
        let (guild, channel) = match self.shown_notice()? {
            Notice::Offline => return Some(self.offline_bar(cx)),
            Notice::VoiceDisabled(guild, channel) => (guild, channel),
            Notice::LurkingGuild(guild) => return Some(self.lurking_guild_bar(guild, cx)),
            Notice::StreamerMode => return Some(self.streamer_mode_bar(cx)),
            Notice::PremiumUncancel(days_left, tier) => {
                return Some(self.premium_uncancel_bar(days_left, tier, cx));
            }
            Notice::GiftPromotionReminder(body) => {
                return Some(self.gift_promotion_reminder_bar(body, cx));
            }
            Notice::PendingMember(guild) => {
                return Some(self.pending_member_bar(guild, cx));
            }
            Notice::BlockFeedback => return Some(self.block_feedback_bar(cx)),
        };
        let text = color("--notice-text-warning");
        Some(
            div()
                .id("app-notice")
                .relative()
                .flex_none()
                .w_full()
                .h(px(36.))
                // `padding-inline: 4px 28px`, centred text on a 36px line.
                .pl(px(4.))
                .pr(px(28.))
                .flex()
                .items_center()
                .justify_center()
                .bg(color("--notice-background-warning"))
                .border_t_1()
                .border_l_1()
                .border_color(color("--app-frame-border"))
                .rounded_tl(px(8.))
                .text_size(px(14.))
                .line_height(px(36.))
                .font_weight(FontWeight(500.))
                .text_color(text)
                .child(dc_intl::tr(
                    "Your voice has been disconnected because you connected at another location.",
                ))
                // `button_Q02kKo`: 24px, a 1px border in the notice's text colour, 3px corners, 10px from the text.
                .child(
                    div()
                        .id("app-notice-reconnect")
                        .ml(px(10.))
                        .h(px(24.))
                        .px(px(10.))
                        .flex()
                        .items_center()
                        .border_1()
                        .border_color(text)
                        .rounded(px(3.))
                        .line_height(px(22.))
                        .cursor_pointer()
                        .hover(|style| style.bg(color("--background-mod-subtle")))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.notice_reconnect(guild, channel, cx);
                        }))
                        .child(dc_intl::tr("Reconnect")),
                )
                // `closeButton_Q02kKo`: 36px square at the right, the small X (`XSmallIcon`, size sm).
                .child(
                    div()
                        .id("app-notice-close")
                        .absolute()
                        .top(px(0.))
                        .right(px(0.))
                        .size(px(36.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.vv.notices.clear();
                            cx.notify();
                        }))
                        .child(icon("mod_close", 18., "--notice-text-warning")),
                )
                .into_any_element(),
        )
    }

    /// Resets the gateway reconnect backoff immediately when the user clicks "Retry now".
    pub(super) fn retry_gateway_reconnect(&mut self, cx: &mut Context<Self>) {
        self.vv.notices.retrying_now = true;
        let _ = self
            .requests
            .send(crate::net::Request::System(dc_gateway::SystemEvent::NetworkOnline));
        cx.notify();
    }

    fn offline_bar(&self, cx: &mut Context<Self>) -> AnyElement {
        let text = color("--notice-text-warning");
        let label = self
            .vv
            .notices
            .reconnect_at
            .map(|at| offline_status_text(at, Instant::now(), self.vv.notices.retrying_now))
            .unwrap_or_else(|| "Reconnecting to Discord\u{2026}".to_owned());
        div()
            .id("app-notice-offline")
            .relative()
            .flex_none()
            .w_full()
            .h(px(36.))
            .px(px(12.))
            .flex()
            .items_center()
            .justify_center()
            .gap(px(8.))
            .bg(color("--notice-background-warning"))
            .border_t_1()
            .border_l_1()
            .border_color(color("--app-frame-border"))
            .rounded_tl(px(8.))
            .text_size(px(14.))
            .line_height(px(36.))
            .font_weight(FontWeight(500.))
            .text_color(text)
            .child(icon("warning_triangle", 16., "--notice-text-warning"))
            .child(label)
            .child(
                div()
                    .id("app-notice-offline-retry")
                    .ml(px(4.))
                    .h(px(24.))
                    .px(px(10.))
                    .flex()
                    .items_center()
                    .border_1()
                    .border_color(text)
                    .rounded(px(4.))
                    .text_size(px(12.))
                    .line_height(px(20.))
                    .cursor_pointer()
                    .hover(|style| style.bg(color("--background-mod-subtle")))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.retry_gateway_reconnect(cx);
                    }))
                    .child("Retry now"),
            )
            .into_any_element()
    }

    fn lurking_guild_bar(&self, guild: Id, cx: &mut Context<Self>) -> AnyElement {
        let name = self
            .stores
            .guild(guild)
            .map(|g| g.name.as_str())
            .unwrap_or("Server");
        let join_label = dc_intl::format("uHN7ny", &[("guild", dc_intl::Arg::Str(name.into()))]);
        let submitting = self
            .lurker_popout
            .as_ref()
            .is_some_and(|p| p.guild_id == guild && p.submitting);
        div()
            .id("lurker-preview-notice")
            .relative()
            .flex_none()
            .w_full()
            .h(px(36.))
            .px(px(12.))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(12.))
            .bg(color("--background-brand"))
            .border_t_1()
            .border_l_1()
            .border_color(color("--app-frame-border"))
            .rounded_tl(px(8.))
            .text_size(px(14.))
            .line_height(px(20.))
            .font_weight(FontWeight(500.))
            .text_color(color("--white"))
            .child(
                div()
                    .id("lurker-notice-back")
                    .h(px(24.))
                    .px(px(10.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .border_1()
                    .border_color(color("--white"))
                    .rounded(px(3.))
                    .cursor_pointer()
                    .hover(|style| style.bg(gpui::rgba(0xffffff1a)))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.leave_lurked_guild_to_discover(cx);
                    }))
                    .child(dc_intl::t("13/7kX")),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .flex()
                    .justify_center()
                    .truncate()
                    .child(dc_intl::t("N/y2WE")),
            )
            .child(
                div()
                    .id("lurker-notice-join")
                    .h(px(24.))
                    .px(px(10.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .border_1()
                    .border_color(color("--white"))
                    .rounded(px(3.))
                    .when(!submitting, |btn| {
                        btn.cursor_pointer()
                            .hover(|style| style.bg(gpui::rgba(0xffffff1a)))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let (key, pending) = super::guild_join::lurker_join_write(
                                    guild,
                                    super::guild_join::source::NOTICE_BAR,
                                );
                                this.send_guild_join(key, pending);
                                cx.notify();
                            }))
                    })
                    .when(submitting, |btn| btn.opacity(0.6))
                    .child(join_label),
            )
            .into_any_element()
    }

    fn pending_member_bar(&self, _guild: Id, cx: &mut Context<Self>) -> AnyElement {
        use super::screening::{PendingBar, pending_bar};
        let status = self.own_join_status();
        let bar = pending_bar(status.as_deref());
        let (message, label, rejected) = match bar {
            PendingBar::Complete => (dc_intl::t("G5YKXP"), dc_intl::t("r8/DT+"), false),
            PendingBar::Submitted => (dc_intl::t("5iLvSx"), dc_intl::t("mqtdmQ"), false),
            PendingBar::Rejected => (dc_intl::t("lk30cY"), dc_intl::t("8RrsHr"), true),
        };
        div()
            .id("pending-member-notice")
            .relative()
            .flex_none()
            .w_full()
            .h(px(40.))
            .px(px(8.))
            .flex()
            .items_center()
            .justify_center()
            .bg(color(if rejected {
                "--background-feedback-mod-critical"
            } else {
                "--brand-600"
            }))
            .border_t_1()
            .border_l_1()
            .border_color(color("--app-frame-border"))
            .rounded_tl(px(8.))
            .child(
                div()
                    .mr(px(16.))
                    .min_w(px(0.))
                    .truncate()
                    .text_size(px(14.))
                    .line_height(px(18.))
                    .font_weight(FontWeight(400.))
                    .text_color(color("--white"))
                    .child(message),
            )
            .child(
                div()
                    .id("pending-member-notice-action")
                    .flex_none()
                    .h(px(32.))
                    .min_w(px(60.))
                    .px(px(11.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(color("--control-overlay-primary-border-default"))
                    .bg(color("--control-overlay-primary-background-default"))
                    .hover(|style| style.bg(color("--control-overlay-primary-background-hover")))
                    .active(|style| style.bg(color("--control-overlay-primary-background-active")))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(14.))
                    .line_height(px(18.))
                    .font_weight(FontWeight(500.))
                    .text_color(color("--control-overlay-primary-text-default"))
                    .child(label)
                    .on_click(cx.listener(move |this, _, _, cx| match bar {
                        PendingBar::Complete => this.open_screening(cx),
                        PendingBar::Submitted => this.ask_withdraw_application(cx),
                        PendingBar::Rejected => this.show_application_denied(cx),
                    })),
            )
            .into_any_element()
    }

    fn streamer_mode_bar(&self, cx: &mut Context<Self>) -> AnyElement {
        div()
            .id("streamer-mode-notice")
            .relative()
            .flex_none()
            .w_full()
            .h(px(36.))
            .pl(px(4.))
            .pr(px(28.))
            .flex()
            .items_center()
            .justify_center()
            .bg(color("--platform-twitch"))
            .border_t_1()
            .border_l_1()
            .border_color(color("--app-frame-border"))
            .rounded_tl(px(8.))
            .text_size(px(14.))
            .line_height(px(36.))
            .font_weight(FontWeight(500.))
            .text_color(color("--white"))
            .child(dc_intl::t("iEgBXp"))
            .child(
                div()
                    .id("streamer-mode-disable")
                    .ml(px(10.))
                    .h(px(24.))
                    .px(px(10.))
                    .flex()
                    .items_center()
                    .border_1()
                    .border_color(color("--white"))
                    .rounded(px(3.))
                    .line_height(px(22.))
                    .cursor_pointer()
                    .hover(|style| style.bg(gpui::rgba(0xffffff1a)))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.disable_streamer_mode(cx);
                    }))
                    .child(dc_intl::t("R9GHya")),
            )
            .child(
                div()
                    .id("streamer-mode-close")
                    .absolute()
                    .top(px(0.))
                    .right(px(0.))
                    .size(px(36.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.vv.notices.streamer_dismissed = true;
                        cx.notify();
                    }))
                    .child(icon("mod_close", 18., "--white")),
            )
            .into_any_element()
    }

    /// `PREMIUM_UNCANCEL` bar (`colorPremiumTier*_Q02kKo`, modules 596339 & 174705): gradient behind white text,
    /// `NitroWheelIcon`, localized copy (`fXv4wm`/`ZOHZMr`/`outyHh`), action button opening `174705` winback modal,
    /// and close button dismissing until `current_period_end`.
    fn premium_uncancel_bar(
        &self,
        days_left: i64,
        tier: dc_state::premium::PremiumType,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (copy, cta) = super::premium_uncancel::notice_copy(tier, days_left);
        div()
            .id("app-notice-premium-uncancel")
            .relative()
            .flex_none()
            .w_full()
            .h(px(36.))
            .pl(px(8.))
            .pr(px(36.))
            .flex()
            .items_center()
            .justify_center()
            .gap(px(8.))
            .bg(super::premium_uncancel::notice_gradient(tier))
            .border_t_1()
            .border_l_1()
            .border_color(color("--app-frame-border"))
            .rounded_tl(px(8.))
            .text_size(px(14.))
            .line_height(px(36.))
            .font_weight(FontWeight(500.))
            .text_color(color("--white"))
            .child(icon("nitro_wheel", 18., "--white"))
            .child(copy)
            .child(
                div()
                    .id("app-notice-premium-uncancel-cta")
                    .ml(px(6.))
                    .h(px(24.))
                    .px(px(10.))
                    .flex()
                    .items_center()
                    .border_1()
                    .border_color(color("--white"))
                    .rounded(px(4.))
                    .line_height(px(22.))
                    .cursor_pointer()
                    .hover(|s| s.bg(gpui::rgba(0xffffff24)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.vv.notices.uncancel_demo = None;
                        this.open_premium_uncancel_modal(days_left, tier, cx);
                    }))
                    .child(cta),
            )
            .child(
                div()
                    .id("app-notice-premium-uncancel-close")
                    .absolute()
                    .top(px(0.))
                    .right(px(0.))
                    .size(px(36.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.vv.notices.uncancel_demo = None;
                        let end = this
                            .premium_subscription()
                            .and_then(|s| s.current_period_end);
                        super::premium_uncancel::dismiss_notice_until(end.as_deref());
                        cx.notify();
                    }))
                    .child(icon("mod_close", 18., "--white")),
            )
            .into_any_element()
    }

    /// Module 823901 (`GiftPromotionReminderNotice`): 36px `colorPremiumTier2_Q02kKo` gradient bar,
    /// 20px gift icon, dynamic promo body, `"Check it out"` (`RzWDqY`) CTA opening Nitro gift flow,
    /// and dismiss `X` (`WAI6xu`).
    fn gift_promotion_reminder_bar(&self, body: String, cx: &mut Context<Self>) -> AnyElement {
        div()
            .id("app-notice-gift-promo")
            .relative()
            .flex_none()
            .w_full()
            .h(px(36.))
            .pl(px(8.))
            .pr(px(36.))
            .flex()
            .items_center()
            .justify_center()
            .gap(px(8.))
            .bg(gpui::linear_gradient(
                90.,
                gpui::linear_color_stop(gpui::rgba(0x8547c6ff), 0.),
                gpui::linear_color_stop(gpui::rgba(0xb845c1ff), 1.),
            ))
            .border_t_1()
            .border_l_1()
            .border_color(color("--app-frame-border"))
            .rounded_tl(px(8.))
            .text_size(px(14.))
            .line_height(px(36.))
            .font_weight(FontWeight(500.))
            .text_color(color("--white"))
            .child(icon("gift", 20., "--white"))
            .child(body)
            .child(
                div()
                    .id("app-notice-gift-promo-cta")
                    .ml(px(6.))
                    .h(px(24.))
                    .px(px(10.))
                    .flex()
                    .items_center()
                    .border_1()
                    .border_color(color("--white"))
                    .rounded(px(4.))
                    .line_height(px(22.))
                    .cursor_pointer()
                    .hover(|s| s.bg(gpui::rgba(0xffffff24)))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.vv.notices.gift_promo_body = None;
                        this.open_purchase(true, cx);
                    }))
                    .child(dc_intl::t("RzWDqY")),
            )
            .child(
                div()
                    .id("app-notice-gift-promo-close")
                    .aria_label(dc_intl::t("WAI6xu"))
                    .absolute()
                    .top(px(0.))
                    .right(px(0.))
                    .size(px(36.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.vv.notices.gift_promo_body = None;
                        cx.notify();
                    }))
                    .child(icon("mod_close", 18., "--white")),
            )
            .into_any_element()
    }

    /// `colorBrand_Q02kKo`: `--brand-500` behind white text, the button white on hover with brand text.
    fn block_feedback_bar(&self, cx: &mut Context<Self>) -> AnyElement {
        div()
            .id("app-notice")
            .relative()
            .flex_none()
            .w_full()
            .h(px(36.))
            .pl(px(4.))
            .pr(px(28.))
            .flex()
            .items_center()
            .justify_center()
            .bg(color("--brand-500"))
            .border_t_1()
            .border_l_1()
            .border_color(color("--app-frame-border"))
            .rounded_tl(px(8.))
            .text_size(px(14.))
            .line_height(px(36.))
            .font_weight(FontWeight(500.))
            .text_color(color("--white"))
            .child(dc_intl::t("0klLS7"))
            .child(
                div()
                    .id("app-notice-block-feedback")
                    .ml(px(10.))
                    .h(px(24.))
                    .px(px(10.))
                    .flex()
                    .items_center()
                    .border_1()
                    .border_color(color("--white"))
                    .rounded(px(3.))
                    .line_height(px(22.))
                    .cursor_pointer()
                    .hover(|style| style.bg(color("--white")).text_color(color("--brand-500")))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.open_feedback(super::feedback::Kind::Block, cx);
                        this.dismiss_block_feedback();
                        cx.notify();
                    }))
                    .child(dc_intl::t("e4y2VM")),
            )
            .child(
                div()
                    .id("app-notice-close")
                    .absolute()
                    .top(px(0.))
                    .right(px(0.))
                    .size(px(36.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.dismiss_block_feedback();
                        cx.notify();
                    }))
                    .child(icon("mod_close", 18., "--white")),
            )
            .into_any_element()
    }

    /// Capture only: `gift-promo-notice [open|close]` (module 823901).
    #[cfg(feature = "capture")]
    pub(crate) fn script_gift_promo_notice(&mut self, arg: &str, cx: &mut Context<Self>) -> String {
        if arg.trim() == "close" {
            self.vv.notices.gift_promo_body = None;
            cx.notify();
            return "gift-promo-notice: closed".to_owned();
        }
        self.vv.notices.gift_promo_body =
            Some("Gift a friend Nitro this week and get a bonus Avatar Decoration!".to_owned());
        cx.notify();
        "gift-promo-notice: open".to_owned()
    }

    /// Capture only: `notice block-feedback`, the block survey's bar as if its predicate held in a sampled session
    /// (the predicate's cache is set and a stored dismissal is cleared).
    #[cfg(feature = "capture")]
    pub(crate) fn script_block_feedback_notice(&mut self) -> String {
        BLOCK_PREDICATE.with(|cell| cell.set(Some((Instant::now(), true))));
        let _ = SAMPLE_FORCED.set(());
        // A dismissal an earlier capture stored (the capture storage, not the account's) would hide it.
        crate::storage::remove(BLOCK_FEEDBACK_KEY);
        crate::storage::remove(&format!("{BLOCK_FEEDBACK_KEY}-untilAtLeast"));
        format!("block feedback notice: {:?}", self.shown_notice())
    }

    /// Reconnect: `selectVoiceChannel(remoteDisconnectVoiceChannelId)` when the channel is still known. Joining sends
    /// this session's voice state, which takes the call back from the other device.
    pub(super) fn notice_reconnect(&mut self, guild: Id, channel: Id, cx: &mut Context<Self>) {
        let known = if guild == 0 {
            self.stores
                .private_channels
                .iter()
                .any(|dm| dm.id == channel)
        } else {
            self.stores
                .guild(guild)
                .is_some_and(|known| known.channels.iter().any(|found| found.id == channel))
        };
        if known {
            self.join_voice(guild, channel, cx);
        } else {
            self.vv.notices.clear();
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_block_survey_asks_about_blocks_between_a_week_and_a_month_old() {
        let now = chrono::DateTime::parse_from_rfc3339("2026-11-18T12:00:00Z")
            .unwrap()
            .timestamp_millis();
        assert!(!recently_blocked(["2026-11-15T12:00:00+00:00"], now));
        assert!(recently_blocked(["2026-11-01T12:00:00+00:00"], now));
        assert!(!recently_blocked(["2026-09-01T12:00:00+00:00"], now));
        assert!(!recently_blocked(["not a date"], now));
        assert!(!recently_blocked(std::iter::empty(), now));
    }

    #[test]
    fn the_notice_holds_from_the_takeover_until_cleared() {
        let mut notices = State::default();
        assert_eq!(notices.shown(), None);
        notices.voice_taken(0, 9);
        assert_eq!(notices.shown(), Some(Notice::VoiceDisabled(0, 9)));
        notices.clear();
        assert_eq!(notices.shown(), None);
    }

    #[test]
    fn gift_promotion_reminder_823901_keys_resolve() {
        assert_eq!(dc_intl::t("RzWDqY"), "Check it out");
        assert!(!dc_intl::t("WAI6xu").is_empty());
    }

    #[test]
    fn streamer_mode_notice_predicate_and_intl() {
        assert!(streamer_mode_notice_shown(true, false));
        assert!(!streamer_mode_notice_shown(true, true));
        assert!(!streamer_mode_notice_shown(false, false));
        assert!(!dc_intl::t("iEgBXp").is_empty());
        assert_eq!(dc_intl::t("R9GHya"), "Disable");
    }

    #[test]
    fn lurking_guild_preview_notice_intl_keys() {
        assert_eq!(dc_intl::t("13/7kX"), "Back");
        assert_eq!(
            dc_intl::t("N/y2WE"),
            "You are currently in preview mode. Join this server to start chatting!"
        );
        assert_eq!(
            dc_intl::format("uHN7ny", &[("guild", dc_intl::Arg::Str("Rust".into()))]),
            "Join Rust"
        );
    }

    #[test]
    fn pending_member_notice_predicate_and_intl() {
        let mut guild = dc_state::Guild {
            id: 42,
            my_pending: true,
            features: vec!["MEMBER_VERIFICATION_GATE_ENABLED".to_owned()],
            ..Default::default()
        };
        assert_eq!(pending_member_notice_guild(Some(&guild), false), Some(42));
        assert_eq!(pending_member_notice_guild(Some(&guild), true), None);
        assert_eq!(pending_member_notice_guild(None, false), None);

        guild.my_pending = false;
        assert_eq!(pending_member_notice_guild(Some(&guild), false), None);
        guild.my_pending = true;

        guild.features.push("GUILD_ONBOARDING".to_owned());
        assert_eq!(pending_member_notice_guild(Some(&guild), false), None);

        guild.features.clear();
        assert_eq!(pending_member_notice_guild(Some(&guild), false), None);

        assert_eq!(
            dc_intl::t("G5YKXP"),
            "You must complete a few more steps before you can start talking in this server."
        );
        assert_eq!(dc_intl::t("r8/DT+"), "Complete");
        assert_eq!(
            dc_intl::t("5iLvSx"),
            "Your application to join the server is awaiting review."
        );
        assert_eq!(dc_intl::t("mqtdmQ"), "Withdraw Application");
        assert_eq!(
            dc_intl::t("lk30cY"),
            "Your application to join the server has been rejected."
        );
        assert_eq!(dc_intl::t("8RrsHr"), "Learn more");
        assert_eq!(dc_intl::t("uneDIi"), "Discoverable");
        assert!(!dc_intl::t("01KOls").is_empty());
    }

    #[test]
    fn offline_status_text_counts_down_and_shows_retrying() {
        let now = Instant::now();
        assert_eq!(
            offline_status_text(now + Duration::from_secs(5), now, true),
            "Reconnecting to Discord\u{2026}"
        );
        assert_eq!(
            offline_status_text(now + Duration::from_millis(2100), now, false),
            "No internet connection \u{2014} reconnecting in 3s\u{2026}"
        );
        assert_eq!(
            offline_status_text(now, now, false),
            "No internet connection \u{2014} reconnecting\u{2026}"
        );
    }
}
