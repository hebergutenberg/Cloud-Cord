//! Bookmarks and reminders (module 880457 for the menu entries, 243656 for the reminder times, 81612 for the
//! requests and toasts): `PUT /users/@me/saved-messages/{channel}/{message}` with `{source, due_at?}`, `DELETE`
//! to remove. The reminder submenu is measured in `design/dom/menus/reminder-submenu-darker-cozy.json` and the
//! toast, which shows under the Inbox button for five seconds, in `design/dom/toasts/reminder-removed-darker-cozy.json`.

use super::{Root, color};
use crate::net::Request;
use chrono::{Datelike, Duration, Local, TimeZone, Timelike};
use dc_state::Id;
use gpui::{
    AnyElement, Context, FontWeight, IntoElement, SharedString, deferred, div, prelude::*, px, svg,
};
use std::time::Instant;

pub(crate) const SAVED_KEY: &str = "saved-messages";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ToastIcon {
    Clock,
    Bookmark,
}

pub(crate) struct Toast {
    pub message: SharedString,
    pub icon: ToastIcon,
    pub until: Instant,
}

/// The app-wide toast (`toast_W6gbBa`): top centre, three seconds.
pub(crate) struct AppToast {
    pub message: String,
    /// The icon (asset path, colour token) a toast names (`P0({icon, iconColor})`), instead of the forward arrow.
    pub icon: Option<(&'static str, &'static str)>,
    /// `success_O41c2-` (green edge, a check, 90px down) rather than `default_O41c2-` (the forward arrow, 40px).
    pub success: bool,
    /// `critical_O41c2-`: the red wash and edge (`P0({variant: "critical"})`).
    pub critical: bool,
    /// A success toast on the `app` surface: `top_W6gbBa` puts it at the top bar's height plus `--space-8` (40px),
    /// where the default and critical ones sit.
    pub at_top: bool,
    pub until: Instant,
}

/// `InboxLastOpenedAt` of module 113367: when the inbox was last opened (Unix milliseconds).
const INBOX_LAST_OPENED_KEY: &str = "InboxLastOpenedAt";

/// `getOverdueMessageReminderCount` and `getMostRecentOverdueDueAt` (module 85109): the reminders due by `now_ms`, and
/// the latest due time among them (0 for none).
pub(crate) fn overdue_reminders<'a>(
    due_times: impl Iterator<Item = &'a str>,
    now_ms: i64,
) -> (usize, i64) {
    due_times
        .filter_map(|due| chrono::DateTime::parse_from_rfc3339(due).ok())
        .map(|due| due.timestamp_millis())
        .filter(|due| *due <= now_ms)
        .fold((0, 0), |(count, latest), due| (count + 1, latest.max(due)))
}

/// Module 113367: the inbox button keeps "N overdue reminder(s)" open while some are overdue and the latest became
/// due after the inbox was last opened.
pub(crate) fn overdue_notice_shown(count: usize, latest_due_ms: i64, last_opened_ms: i64) -> bool {
    count > 0 && latest_due_ms > last_opened_ms
}

/// moment's `humanize()` with its default thresholds in the interface locale, as the reminder labels use it.
pub(crate) fn humanize(milliseconds: i64) -> String {
    dc_intl::humanize(milliseconds, false)
}

/// The five preset reminder times (`b` in module 243656) as (label, due time), now being `now`.
pub(crate) fn reminder_choices(
    now: chrono::DateTime<Local>,
) -> Vec<(&'static str, chrono::DateTime<Local>)> {
    let nine = |date: chrono::NaiveDate| {
        Local
            .from_local_datetime(&date.and_hms_opt(9, 0, 0).unwrap_or_default())
            .single()
            .unwrap_or(now)
    };
    let today = now.date_naive();
    let (morning_label, morning) = if now.hour() >= 9 {
        (
            dc_intl::tr("Tomorrow at 9:00am"),
            nine(today + Duration::days(1)),
        )
    } else {
        (dc_intl::tr("Today at 9:00am"), nine(today))
    };
    // `day(1)` for Sunday, or Monday before 9:00; otherwise `day(8)`: next week's Monday.
    let weekday = now.weekday().num_days_from_sunday();
    let before_nine = nine(today) > now;
    let monday_offset = if weekday == 0 || (weekday == 1 && before_nine) {
        1
    } else {
        8
    };
    let monday = today - Duration::days(i64::from(weekday)) + Duration::days(monday_offset);
    vec![
        (dc_intl::tr("in 30m"), now + Duration::minutes(30)),
        (dc_intl::tr("in 1h"), now + Duration::hours(1)),
        (dc_intl::tr("in 4h"), now + Duration::hours(4)),
        (morning_label, morning),
        (dc_intl::tr("Monday at 9:00am"), nine(monday)),
    ]
}

fn clamped_toast_duration_ms(raw_ms: u64) -> u64 {
    raw_ms.clamp(3000, 20_000)
}

fn should_clear_toast(current_until: Instant, expected_until: Instant, now: Instant) -> bool {
    current_until == expected_until || current_until <= now
}

impl Root {
    pub(super) fn request_saved(&mut self) {
        let _ = self.requests.send(Request::Fetch {
            key: SAVED_KEY.to_owned(),
            route: "/users/@me/saved-messages?bookmark_ids=true".to_owned(),
        });
    }

    /// Whether the last read of the saved messages found none to give (`404`). The official store takes that as
    /// an empty list and is no longer stale, so opening the inbox does not ask again.
    pub(super) fn saved_unavailable(&self) -> bool {
        self.fetched
            .get(SAVED_KEY)
            .is_some_and(|body| body["fetch_failed"] == true && body["status"] == 404)
    }

    /// The saved state of a message: `None` unsaved, `Some(None)` bookmarked, `Some(Some(due))` a reminder.
    pub(super) fn saved_state(&self, channel: Id, message: Id) -> Option<Option<String>> {
        self.stores
            .saved
            .get(&(channel, message))
            .cloned()
            .or_else(|| self.stores.bookmark_ids.contains(&message).then_some(None))
    }

    pub(super) fn show_toast(
        &mut self,
        message: impl Into<SharedString>,
        icon: ToastIcon,
        cx: &mut Context<Self>,
    ) {
        let duration = std::time::Duration::from_secs(5);
        let until = Instant::now() + duration;
        self.toast = Some(Toast {
            message: message.into(),
            icon,
            until,
        });
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(duration).await;
            let _ = this.update(cx, |this, cx| {
                if this
                    .toast
                    .as_ref()
                    .is_some_and(|toast| should_clear_toast(toast.until, until, Instant::now()))
                {
                    this.toast = None;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// The harness's `toast <kind>`: the forward toast (module 92961) or the reminder toast under the Inbox.
    #[cfg(feature = "capture")]
    pub(crate) fn script_toast(&mut self, kind: &str, cx: &mut Context<Self>) -> &'static str {
        match kind {
            "forwarded" => self.show_app_toast(dc_intl::tr("Message forwarded!"), cx),
            "reminder-removed" => {
                self.show_toast(dc_intl::tr("Reminder removed."), ToastIcon::Clock, cx)
            }
            _ => return "usage: toast forwarded | toast reminder-removed",
        }
        "shown"
    }

    pub(in crate::ui) fn show_app_toast(&mut self, message: &'static str, cx: &mut Context<Self>) {
        self.put_app_toast(message.to_owned(), false, cx);
    }

    /// `showBlockSuccessToast` and the other `P0({variant: "success"})` toasts.
    pub(in crate::ui) fn show_success_toast(&mut self, message: String, cx: &mut Context<Self>) {
        self.put_app_toast(message, true, cx);
    }

    /// `P0({text, icon, iconColor})`: the default toast with its own icon.
    pub(in crate::ui) fn put_icon_toast(
        &mut self,
        message: String,
        icon: (&'static str, &'static str),
        cx: &mut Context<Self>,
    ) {
        self.put_app_toast(message, false, cx);
        if let Some(toast) = self.app_toast.as_mut() {
            toast.icon = Some(icon);
        }
    }

    /// `P0({text, variant: "critical"})`: `CircleErrorIcon` in `--icon-feedback-critical` (module 994484) over the
    /// critical wash.
    pub(in crate::ui) fn put_critical_toast(&mut self, message: String, cx: &mut Context<Self>) {
        self.put_app_toast(message, false, cx);
        if let Some(toast) = self.app_toast.as_mut() {
            toast.icon = Some((
                "icons/standing_circle_error.svg",
                "--icon-feedback-critical",
            ));
            toast.critical = true;
        }
    }

    /// `P0({text, variant: "success"})` on the `app` surface (no offset given): the success look, 40px down.
    pub(in crate::ui) fn put_top_success_toast(&mut self, message: String, cx: &mut Context<Self>) {
        self.put_app_toast(message, true, cx);
        if let Some(toast) = self.app_toast.as_mut() {
            toast.at_top = true;
        }
    }

    pub(in crate::ui) fn put_app_toast(
        &mut self,
        message: String,
        success: bool,
        cx: &mut Context<Self>,
    ) {
        // `minToastDurationMs` (Accessibility, Notification Duration) lengthens the toast; never below the 3s default.
        let duration =
            std::time::Duration::from_millis(clamped_toast_duration_ms(self.toast_duration_ms()));
        let until = Instant::now() + duration;
        self.app_toast = Some(AppToast {
            message,
            icon: None,
            success,
            critical: false,
            at_top: false,
            until,
        });
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(duration).await;
            let _ = this.update(cx, |this, cx| {
                if this
                    .app_toast
                    .as_ref()
                    .is_some_and(|toast| should_clear_toast(toast.until, until, Instant::now()))
                {
                    this.app_toast = None;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// `wrapper_O41c2-`: 12px padding and radius on `--background-surface-highest` with a `--border-normal` edge,
    /// an 18px icon in `--icon-feedback-positive`, 16/20 text; 40px from the top, centred.
    pub(super) fn app_toast_layer(&self) -> Vec<AnyElement> {
        let now = Instant::now();
        let active = self.app_toast.as_ref().filter(|toast| toast.until > now);
        crate::ui::motion::toasts::frames(
            active.map(|toast| (toast.message.as_str(), toast.success, toast.until)),
        )
        .into_iter()
        .map(|(message, success, opacity, offset)| {
            let icon = active.and_then(|toast| toast.icon);
            let critical = active.is_some_and(|toast| toast.critical);
            let at_top = active.is_some_and(|toast| toast.at_top);
            // A name with emoji in it ("Switched to ...") shows Discord's pictures (`.emoji`, 1.375em of 16px).
            let message = match self.emoji_text(
                &message,
                (16., 400., 22.),
                20.,
                super::hsla("--text-strong"),
            ) {
                Some(line) => line.into_any_element(),
                None => message.into_any_element(),
            };
            let variant = if critical {
                ToastVariant::Critical
            } else if success {
                ToastVariant::Success
            } else {
                ToastVariant::Default
            };
            toast_view(message, variant, at_top, icon, opacity, offset)
        })
        .collect()
    }
}

/// One toast, `opacity` and `offset` being its enter or leave pose.
fn toast_view(
    message: AnyElement,
    variant: ToastVariant,
    at_top: bool,
    icon: Option<(&'static str, &'static str)>,
    opacity: f32,
    offset: f32,
) -> AnyElement {
    let low = variant == ToastVariant::Success && !at_top;
    deferred(
        div()
            .absolute()
            .top(px((if low { 90. } else { 40. }) + offset))
            .opacity(opacity)
            .left(px(0.))
            .right(px(0.))
            .flex()
            .justify_center()
            .child(toast_pill_variant(message, variant, icon, true)),
    )
    .with_priority(110)
    .into_any_element()
}

/// The toast's box (`wrapper_O41c2-`): icon and text. A plain toast that names no icon gets the forwarded one when
/// `default_icon` is set; otherwise it has none (`v` of module 994484 draws no icon for the default variant).
pub(super) fn toast_pill(
    message: AnyElement,
    success: bool,
    icon: Option<(&'static str, &'static str)>,
    default_icon: bool,
) -> gpui::Div {
    let variant = if success {
        ToastVariant::Success
    } else {
        ToastVariant::Default
    };
    toast_pill_variant(message, variant, icon, default_icon)
}

/// The variant classes of `wrapper_O41c2-` and `baselayer_O41c2-`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ToastVariant {
    Default,
    Success,
    Critical,
}

/// [`toast_pill`] in any variant.
fn toast_pill_variant(
    message: AnyElement,
    variant: ToastVariant,
    icon: Option<(&'static str, &'static str)>,
    default_icon: bool,
) -> gpui::Div {
    let success = variant == ToastVariant::Success;
    let critical = variant == ToastVariant::Critical;
    let icon = icon.or(if success {
        Some(("icons/toast_success.svg", "--icon-feedback-positive"))
    } else if default_icon {
        Some(("icons/toast_forwarded.svg", "--icon-feedback-positive"))
    } else {
        None
    });
    div()
        .relative()
        // A toast blocks no pointer: a web view under it steps aside (`web_frames.rs`).
        .child(super::web_frames::layer_probe())
        // `padding: var(--space-12)` with the edge on the absolute `baselayer_O41c2-`, so the 1px border
        // comes out of the padding: 44 tall for one line (`toasts/forwarded`).
        .p(px(11.))
        .rounded(px(12.))
        .border_1()
        .when(!success && !critical, |this| {
            this.border_color(color("--border-normal"))
                .bg(color("--background-surface-highest"))
        })
        // `.critical_O41c2-`: the same base under `--toast-critical-background` and `--toast-critical-border`.
        .when(critical, |this| {
            this.border_color(color("--toast-critical-border")).bg(
                super::settings::client_theme::solid("--background-base-low"),
            )
        })
        // `.success_O41c2-`: `--background-base-low` under the `baselayer_O41c2- success` wash and edge
        // (`--toast-success-background`, `--toast-success-border`).
        .when(success, |this| {
            this.border_color(color("--toast-success-border"))
                .bg(super::settings::client_theme::solid("--background-base-low"))
        })
        .shadow(vec![super::shadow_high()])
        .flex()
        .items_center()
        .gap(px(8.))
        .when(success || critical, |this| {
            this.child(
                div()
                    .absolute()
                    .inset_0()
                    .rounded(px(12.))
                    .bg(color(if critical {
                        "--toast-critical-background"
                    } else {
                        "--toast-success-background"
                    })),
            )
        })
        .relative()
        .children(
            icon.map(|(path, token)| svg().path(path).size(px(18.)).text_color(color(token))),
        )
        .child(
            div()
                .text_size(px(16.))
                .line_height(px(20.))
                .text_color(color("--text-strong"))
                .child(message),
        )
}

impl Root {
    /// `Vc` of module 113367: the inbox was opened (or the notice dismissed with Escape) now.
    pub(super) fn mark_inbox_opened(&mut self) {
        crate::storage::set(
            INBOX_LAST_OPENED_KEY,
            serde_json::json!(chrono::Utc::now().timestamp_millis()),
        );
    }

    /// The overdue reminders' text when the notice shows.
    fn overdue_notice(&self) -> Option<String> {
        let now = chrono::Utc::now().timestamp_millis();
        let (count, latest) = overdue_reminders(
            self.stores.saved.values().filter_map(|due| due.as_deref()),
            now,
        );
        let opened = crate::storage::get(INBOX_LAST_OPENED_KEY)
            .and_then(|value| value.as_i64())
            .unwrap_or(0);
        overdue_notice_shown(count, latest, opened).then(|| dc_intl::t!("yBmFPA", count = count))
    }

    /// Escape while reminders are overdue records the time (the notice ends); true when it did. The key is not
    /// consumed: whatever else Escape closes still closes.
    pub(super) fn overdue_notice_escape(&mut self) -> bool {
        if self.overdue_notice().is_some() {
            self.mark_inbox_opened();
            return true;
        }
        false
    }

    /// Bookmark Message / Remove Bookmark.
    pub(super) fn toggle_bookmark(&mut self, channel: Id, message: Id, cx: &mut Context<Self>) {
        let bookmarked = self.saved_state(channel, message).is_some();
        if bookmarked {
            self.stores.bookmark_ids.remove(&message);
            self.stores.saved.remove(&(channel, message));
        } else {
            self.stores.saved.insert((channel, message), None);
        }
        let _ = self.requests.send(Request::Save {
            channel,
            message,
            due_at: None,
            save: !bookmarked,
        });
        if bookmarked {
            self.show_toast(dc_intl::tr("Bookmark removed."), ToastIcon::Bookmark, cx);
        } else {
            self.show_toast(
                dc_intl::tr("Bookmark added. For your eyes only."),
                ToastIcon::Bookmark,
                cx,
            );
        }
    }

    pub(super) fn set_reminder(
        &mut self,
        channel: Id,
        message: Id,
        due: chrono::DateTime<Local>,
        cx: &mut Context<Self>,
    ) {
        let due_at = due
            .with_timezone(&chrono::Utc)
            .format("%Y-%m-%dT%H:%M:%S%.3fZ")
            .to_string();
        self.stores.bookmark_ids.remove(&message);
        self.stores
            .saved
            .insert((channel, message), Some(due_at.clone()));
        let _ = self.requests.send(Request::Save {
            channel,
            message,
            due_at: Some(due_at),
            save: true,
        });
        self.show_toast(dc_intl::tr("Reminder added."), ToastIcon::Clock, cx);
    }

    pub(super) fn complete_reminder(&mut self, channel: Id, message: Id, cx: &mut Context<Self>) {
        self.stores.saved.remove(&(channel, message));
        let _ = self.requests.send(Request::Save {
            channel,
            message,
            due_at: None,
            save: false,
        });
        self.show_toast(dc_intl::tr("Reminder removed."), ToastIcon::Clock, cx);
    }

    /// The reminder submenu: `Remind Me` and the five times plus Custom..., or for a reminder already set, its due
    /// time with Mark Complete, then `Edit Reminder` and the times.
    pub(super) fn reminder_rows(
        &self,
        channel: Id,
        message: Id,
        cx: &mut Context<Self>,
    ) -> Vec<(AnyElement, f32)> {
        let due = self
            .saved_state(channel, message)
            .flatten()
            .and_then(|due| chrono::DateTime::parse_from_rfc3339(&due).ok());
        let now = Local::now();
        let label = |text: String| {
            div()
                .min_h(px(32.))
                .p(px(8.))
                .text_size(px(14.))
                .line_height(px(20.))
                .font_weight(FontWeight(500.))
                .text_color(color("--text-muted"))
                .child(text)
                .into_any_element()
        };
        let item = |id: SharedString, text: &'static str| {
            div()
                .id(id)
                .h(px(34.))
                .p(px(8.))
                .rounded(px(2.))
                .cursor_pointer()
                .hover(|style| {
                    style
                        .bg(color("--interactive-background-hover"))
                        .rounded(px(4.))
                })
                .text_size(px(14.))
                .line_height(px(18.))
                .font_weight(FontWeight(500.))
                .text_color(color("--text-strong"))
                .child(text)
        };
        let mut rows: Vec<(AnyElement, f32)> = Vec::new();
        if let Some(due) = due {
            let left = due.timestamp_millis() - now.timestamp_millis();
            // `H4gnX9` / `Uq7Y+7`.
            let text = if left >= 0 {
                dc_intl::t!("H4gnX9", duration = humanize(left))
            } else {
                dc_intl::t!("Uq7Y+7", duration = humanize(left))
            };
            rows.push((label(text), 36.));
            rows.push((
                item("reminder-complete".into(), dc_intl::tr("Mark Complete"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.menu = None;
                        this.submenu = None;
                        this.complete_reminder(channel, message, cx);
                    }))
                    .into_any_element(),
                34.,
            ));
            rows.push((label(dc_intl::tr("Edit Reminder").to_owned()), 36.));
        } else {
            rows.push((label(dc_intl::tr("Remind Me").to_owned()), 36.));
        }
        for (index, (text, time)) in reminder_choices(now).into_iter().enumerate() {
            rows.push((
                item(SharedString::from(format!("reminder-choice-{index}")), text)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.menu = None;
                        this.submenu = None;
                        this.set_reminder(channel, message, time, cx);
                    }))
                    .into_any_element(),
                34.,
            ));
        }
        rows.push((
            item("reminder-custom".into(), dc_intl::tr("Custom..."))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.menu = None;
                    this.submenu = None;
                    this.custom_reminder =
                        Some(super::reminder_modal::CustomReminder::new(channel, message));
                    cx.notify();
                }))
                .into_any_element(),
            34.,
        ));
        rows
    }

    /// The toast under the Inbox button: a rich tooltip with its caret at the end, pointing up at the button.
    pub(super) fn toast_layer(&self) -> Option<AnyElement> {
        // Module 113367: the toast while it shows, else the overdue reminders (a clock in `TEXT_STRONG`).
        let now = Instant::now();
        let active_toast = self.toast.as_ref().filter(|toast| toast.until > now);
        let (message, icon, icon_color): (SharedString, ToastIcon, &str) = match active_toast {
            Some(toast) => (toast.message.clone(), toast.icon, "--status-positive"),
            None => (
                self.overdue_notice()?.into(),
                ToastIcon::Clock,
                "--text-strong",
            ),
        };
        let inbox = self.tip_anchors.borrow().get("bar-inbox").copied()?;
        let (icon_file, size) = match icon {
            ToastIcon::Clock => ("menu_create_reminder", 18.),
            ToastIcon::Bookmark => ("menu_remove_bookmark", 18.),
        };
        // The caret's tip sits on the button's centre, 8px in from the toast's right edge.
        let right_edge = f32::from(inbox.center().x) + 16.;
        let top = f32::from(inbox.bottom()) + 7.;
        Some(
            deferred(
                div()
                    .absolute()
                    .top(px(top))
                    .right(px(0.))
                    .left(px(0.))
                    .child(
                        div().absolute().top(px(0.)).left(px(right_edge)).child(
                            div()
                                .absolute()
                                .right(px(0.))
                                .top(px(0.))
                                // The toast blocks no pointer: a web view under it steps aside (`web_frames.rs`).
                                .child(super::web_frames::layer_probe())
                                .rounded(px(8.))
                                .bg(color("--background-surface-high"))
                                .border_1()
                                .border_color(color("--border-subtle"))
                                .shadow(vec![gpui::BoxShadow {
                                    color: gpui::hsla(0., 0., 0., 0.24),
                                    offset: gpui::point(px(0.), px(12.)),
                                    blur_radius: px(24.),
                                    spread_radius: px(0.),
                                    inset: false,
                                }])
                                .py(px(8.))
                                .px(px(12.))
                                .flex()
                                .gap(px(8.))
                                .items_center()
                                .child(
                                    div().w(px(20.)).flex().justify_center().child(
                                        svg()
                                            .path(format!("icons/{icon_file}.svg"))
                                            .size(px(size))
                                            .text_color(color(icon_color)),
                                    ),
                                )
                                .child(
                                    div()
                                        .whitespace_nowrap()
                                        .text_size(px(14.))
                                        .line_height(px(18.))
                                        .text_color(color("--text-default"))
                                        .child(message),
                                )
                                .child(
                                    svg()
                                        .path("icons/toast_caret_up.svg")
                                        .absolute()
                                        .right(px(8.))
                                        .top(px(-8.))
                                        .w(px(16.))
                                        .h(px(10.))
                                        .text_color(color("--background-surface-high")),
                                ),
                        ),
                    ),
            )
            .with_priority(3)
            .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{humanize, reminder_choices};
    use chrono::{Local, TimeZone};

    #[test]
    fn the_success_toast_takes_each_themes_own_wash_and_edge() {
        // `baselayer_O41c2-.success_O41c2-` reads `--toast-success-background` / `-border`, which the dark palette
        // sets heavier (0.2) than the others (0.12): a fixed `--opacity-green-12` wash was wrong under dark.
        use dc_tokens::Theme;
        let wash = |theme: Theme| theme.color("--toast-success-background") & 0xff;
        for theme in [Theme::Dark, Theme::Light, Theme::Darker, Theme::Midnight] {
            assert!(wash(theme) > 0, "{theme:?}");
            assert_eq!(theme.color("--toast-success-border") & 0xff, 0xff);
        }
        assert_ne!(wash(Theme::Dark), wash(Theme::Darker));
    }

    #[test]
    fn overdue_reminders_count_and_their_latest_due_time() {
        use super::{overdue_notice_shown, overdue_reminders};
        let due = [
            "2026-11-17T10:00:00+00:00",
            "2026-11-17T12:00:00+00:00",
            "2026-11-19T12:00:00+00:00",
        ];
        let now = chrono::DateTime::parse_from_rfc3339("2026-11-18T00:00:00+00:00")
            .unwrap()
            .timestamp_millis();
        let (count, latest) = overdue_reminders(due.iter().copied(), now);
        assert_eq!(count, 2);
        let noon = chrono::DateTime::parse_from_rfc3339(due[1])
            .unwrap()
            .timestamp_millis();
        assert_eq!(latest, noon);
        // Shown until the inbox is opened after the latest one became due.
        assert!(overdue_notice_shown(count, latest, noon - 1));
        assert!(!overdue_notice_shown(count, latest, noon));
        assert!(!overdue_notice_shown(0, 0, 0));
        assert_eq!(dc_intl::t!("yBmFPA", count = 2usize), "2 overdue reminders");
    }

    #[test]
    fn humanize_follows_moment() {
        assert_eq!(humanize(30_000), "a few seconds");
        assert_eq!(humanize(60_000), "a minute");
        assert_eq!(humanize(30 * 60_000), "30 minutes");
        assert_eq!(humanize(59 * 60_000), "an hour");
        assert_eq!(humanize(4 * 3_600_000), "4 hours");
        assert_eq!(humanize(-25 * 3_600_000), "a day");
    }

    #[test]
    fn morning_and_monday_follow_the_bundle() {
        // A Sunday at 03:00: today at 9, and Monday is tomorrow.
        let sunday = Local
            .with_ymd_and_hms(2026, 11, 8, 3, 0, 0)
            .single()
            .unwrap();
        let choices = reminder_choices(sunday);
        assert_eq!(choices[3].0, "Today at 9:00am");
        assert_eq!(choices[4].1.date_naive().to_string(), "2026-11-09");
        // A Tuesday afternoon: tomorrow at 9, Monday next week.
        let tuesday = Local
            .with_ymd_and_hms(2026, 11, 10, 15, 0, 0)
            .single()
            .unwrap();
        let choices = reminder_choices(tuesday);
        assert_eq!(choices[3].0, "Tomorrow at 9:00am");
        assert_eq!(choices[4].1.date_naive().to_string(), "2026-11-16");
    }

    #[test]
    fn app_toast_duration_clamps_and_early_wake_still_clears_matching_toast() {
        use super::{clamped_toast_duration_ms, should_clear_toast};
        use std::time::{Duration, Instant};

        assert_eq!(clamped_toast_duration_ms(0), 3000);
        assert_eq!(clamped_toast_duration_ms(5000), 5000);
        assert_eq!(clamped_toast_duration_ms(99_000), 20_000);

        let now = Instant::now();
        let expected = now + Duration::from_millis(3000);
        // Windows timer wakes 1ms early: the same toast must still clear.
        assert!(should_clear_toast(
            expected,
            expected,
            expected - Duration::from_millis(1)
        ));
        // A newer replacement toast has a later deadline and must not be cleared by the old timer.
        let newer = expected + Duration::from_millis(500);
        assert!(!should_clear_toast(newer, expected, now + Duration::from_secs(3)));
        // Once past its deadline, even a replacement toast would clear.
        assert!(should_clear_toast(
            newer,
            expected,
            newer + Duration::from_millis(1)
        ));
    }
}
