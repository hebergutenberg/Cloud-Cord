//! Composer notice: modules 620014 and 960850; `cooldownWrapper_bbCgC2` in the channel DOM.
use super::{Root, color, icon, tooltip};
use crate::parity::Parity;
use dc_state::{Id, slowmode::Kind};
use gpui::{AnyElement, Context, FontWeight, IntoElement, div, prelude::*, px};
use std::time::{Duration, Instant};

fn cooldown_label(millis: u64, bypass: bool) -> String {
    if bypass {
        return "Slowmode Immune".to_owned();
    }
    if millis == 0 {
        return "Slowmode is enabled.".to_owned();
    }
    let seconds = millis / 1000;
    if seconds >= 3600 {
        format!(
            "{}:{:02}:{:02}",
            seconds / 3600,
            (seconds / 60) % 60,
            seconds % 60
        )
    } else {
        format!("{}:{:02}", seconds / 60, seconds % 60)
    }
}

fn interval_text(seconds: u64) -> String {
    let unit =
        |count: u64, name: &str| format!("{count} {name}{}", if count == 1 { "" } else { "s" });
    let duration = if seconds < 60 {
        format!("{}.", unit(seconds, "second"))
    } else if seconds < 3600 {
        format!(
            "{} {}",
            unit(seconds / 60, "minute"),
            if seconds.is_multiple_of(60) {
                String::new()
            } else {
                unit(seconds % 60, "second")
            }
        )
    } else {
        let minutes = (seconds % 3600) / 60;
        format!(
            "{} {} {}",
            unit(seconds / 3600, "hour"),
            if minutes == 0 {
                String::new()
            } else {
                unit(minutes, "minute")
            },
            if seconds.is_multiple_of(60) {
                String::new()
            } else {
                unit(seconds % 60, "second")
            }
        )
    };
    format!("Slowmode is enabled. Members can send one message every {duration}")
}

impl Root {
    pub(super) fn restore_slowmode_draft(&mut self, cx: &mut Context<Self>) {
        self.sync_channel_attachments();
        let Some(channel) = self.channel else {
            return;
        };
        if !self.composer.read(cx).text().is_empty()
            || !self.pending_files.is_empty()
            || self.replying.is_some()
        {
            return;
        }
        let Some(draft) = self
            .slowmode_rejected
            .get_mut(&channel)
            .and_then(|queue| queue.pop_front())
        else {
            return;
        };
        self.composer
            .update(cx, |composer, _| composer.set_text(&draft.content));
        self.pending_files = draft
            .files
            .into_iter()
            .filter_map(super::uploads::Pending::from_upload)
            .collect();
        if let Some((_, message, ping)) = draft.reply {
            self.replying = self
                .stores
                .messages
                .get(&channel)
                .and_then(|messages| messages.iter().find(|known| known.id == message))
                .cloned();
            self.reply_ping = ping;
        }
    }

    pub(super) fn slowmode_channel(&self, channel: Id) -> Option<(u64, bool)> {
        let me = self.stores.me()?;
        self.stores.guilds.iter().find_map(|guild| {
            if let Some(target) = guild.channels.iter().find(|known| known.id == channel) {
                return Some((
                    target.rate_limit_per_user,
                    dc_state::permissions::can_in_channel(
                        guild,
                        target,
                        me,
                        dc_state::permissions::BYPASS_SLOWMODE,
                    ),
                ));
            }
            let thread = guild.threads.iter().find(|known| known.id == channel)?;
            let bypass = match guild
                .channels
                .iter()
                .find(|known| known.id == thread.parent_id)
            {
                Some(parent) => dc_state::permissions::can_in_channel(
                    guild,
                    parent,
                    me,
                    dc_state::permissions::BYPASS_SLOWMODE,
                ),
                None => dc_state::permissions::can_in_guild(
                    guild,
                    me,
                    dc_state::permissions::BYPASS_SLOWMODE,
                ),
            };
            Some((thread.rate_limit_per_user, bypass))
        })
    }

    pub(super) fn set_slowmode(
        &mut self,
        channel: Id,
        kind: Kind,
        millis: Option<u64>,
        cx: &mut Context<Self>,
    ) {
        let Some((rate, bypass)) = self.slowmode_channel(channel) else {
            return;
        };
        let now = Instant::now();
        match millis {
            Some(millis) => self.slowmode.set(channel, kind, rate, bypass, millis, now),
            None => self.slowmode.reset(channel, kind, rate, bypass, now),
        }
        if !self.slowmode_ticking
            && let Some(mut delay) = self.slowmode.next_tick_delay(now)
        {
            self.slowmode_ticking = true;
            cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(delay).await;
                    let next = this
                        .update(cx, |this, cx| {
                            let now = Instant::now();
                            this.slowmode.tick(now);
                            let next = this.slowmode.next_tick_delay(now);
                            this.slowmode_ticking = next.is_some();
                            cx.notify();
                            next
                        })
                        .ok()
                        .flatten();
                    let Some(next) = next else {
                        break;
                    };
                    delay = next;
                }
            })
            .detach();
        }
        cx.notify();
    }

    pub(super) fn hold_slowmode(&mut self, text: &str, cx: &mut Context<Self>) -> bool {
        let Some(channel) = self.channel else {
            return false;
        };
        let Some((rate, bypass)) = self.slowmode_channel(channel) else {
            return false;
        };
        if !self
            .slowmode
            .is_channel_on_cooldown(channel, Kind::SendMessage, rate, bypass)
        {
            return false;
        }
        self.composer
            .update(cx, |composer, _| composer.set_text(text));
        self.slowmode_emphasis = Some(Instant::now());
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(1)).await;
            let _ = this.update(cx, |_, cx| cx.notify());
        })
        .detach();
        cx.notify();
        true
    }

    #[cfg(feature = "capture")]
    pub(crate) fn script_slowmode(&mut self, millis: u64, cx: &mut Context<Self>) {
        if let Some(channel) = self.channel {
            self.set_slowmode(channel, Kind::SendMessage, Some(millis), cx);
        }
    }

    /// Capture-only permission view, confined to the fixture. It never writes the guild or account.
    #[cfg(feature = "capture")]
    pub(crate) fn script_slowmode_fixture(&mut self, millis: u64, cx: &mut Context<Self>) {
        const FIXTURE: Id = 1568692564637524109;
        if self.guild != Some(FIXTURE) {
            return;
        }
        let Some(channel) = self.channel else {
            return;
        };
        let Some(guild) = self
            .stores
            .guilds
            .iter_mut()
            .find(|guild| guild.id == FIXTURE)
        else {
            return;
        };
        let Some(target) = guild
            .channels
            .iter_mut()
            .find(|target| target.id == channel && target.kind == dc_state::ChannelKind::Text)
        else {
            return;
        };
        target.rate_limit_per_user = 5;
        guild.owner_id = None;
        guild.role_permissions.values_mut().for_each(|bits| {
            *bits &=
                !(dc_state::permissions::ADMINISTRATOR | dc_state::permissions::BYPASS_SLOWMODE)
        });
        self.set_slowmode(channel, Kind::SendMessage, Some(millis), cx);
    }

    #[cfg(feature = "capture")]
    pub(crate) fn script_slowmode_rejection(&mut self, cx: &mut Context<Self>) {
        if self.guild != Some(1568692564637524109) {
            return;
        }
        if let Some(channel) = self.channel {
            self.update(
                crate::net::Update::SlowmodeRejected {
                    channel,
                    draft: crate::net::RejectedDraft {
                        content: "Recovered slowmode draft".to_owned(),
                        files: Vec::new(),
                        reply: None,
                    },
                    reason: None,
                },
                cx,
            );
        }
    }

    pub(super) fn slowmode_notice(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let channel_id = self.channel?;
        let (rate, bypass) = self.slowmode_channel(channel_id)?;
        if rate == 0 {
            return None;
        }
        let label = cooldown_label(
            self.slowmode
                .get_slowmode_cooldown_guess(channel_id, Kind::SendMessage),
            bypass,
        );
        let foreground = if self
            .slowmode_emphasis
            .is_some_and(|at| at.elapsed() < Duration::from_secs(1))
        {
            "--text-feedback-critical"
        } else {
            "--text-muted"
        };
        let notice = div()
            .parity("slowmode-notice")
            .py(px(3.))
            .pl(px(8.))
            .pr(px(16.))
            .flex()
            .items_center()
            .child(
                div()
                    .ml(px(4.))
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .text_size(px(12.))
                    .line_height(px(16.))
                    .font_weight(FontWeight(500.))
                    .font_features(gpui::FontFeatures(std::sync::Arc::new(vec![
                        ("kern".to_owned(), 1),
                        ("tnum".to_owned(), 1),
                    ])))
                    .text_color(color(foreground))
                    .child(icon("slowmode", 12., foreground))
                    .child(label),
            );
        Some(
            // `.cooldownWrapper_bbCgC2`: a flex sibling of the typing text in the footer row, `margin-inline-start:
            // auto; overflow: hidden`; the row (`typing_row`) places it.
            div()
                .flex()
                .ml_auto()
                .overflow_hidden()
                .child(self.with_tip(
                    "slowmode",
                    tooltip::Tip::body(
                        tooltip::Body::Text(interval_text(rate).into()),
                        tooltip::Side::Top,
                    ),
                    notice,
                    cx,
                ))
                .into_any_element(),
        )
    }
}

/// The footer row above the composer (`.inTextChannel_U9Tvvz.base_U9Tvvz`): `inset-inline: 0`, 24px high, a flex row
/// with `padding-inline-start: --space-md`. The typing line (`flex: 1 1 auto; overflow: hidden`) comes first and the
/// slowmode notice after it (`margin-inline-start: auto`), so the typing text is cut before the notice.
pub(super) fn typing_row_layout(
    typing: Option<AnyElement>,
    notice: Option<AnyElement>,
) -> gpui::Div {
    div()
        .absolute()
        .left_0()
        .right_0()
        .top(px(-24.))
        .h(px(24.))
        .pl(px(16.))
        .flex()
        .items_center()
        .children(typing)
        .children(notice)
}

/// The typing sentence as one run of text (`.text_U9Tvvz > strong`: `--text-default`, semibold), so the ellipsis
/// comes at the end of the whole line.
pub(super) fn typing_text(runs: Vec<(String, Option<Box<str>>)>) -> gpui::StyledText {
    let mut text = String::new();
    let mut bold = Vec::new();
    for (run, tag) in runs {
        let start = text.len();
        text.push_str(&run);
        if tag.as_deref() == Some("$b") {
            bold.push(start..text.len());
        }
    }
    gpui::StyledText::new(text).with_highlights(bold.into_iter().map(|range| {
        (
            range,
            gpui::HighlightStyle {
                font_weight: Some(FontWeight(600.)),
                color: Some(color("--text-default").into()),
                ..Default::default()
            },
        )
    }))
}

/// Module 620014 `X`: the typing sentence's string for `count` people. One, two and three name them (`lJ9sZX`,
/// `rB0CUa`, `StKThj`), more read "Several people" (`Q8lUnE`); while one to three names do not fit the row, it reads
/// "Multiple people" (`qD/0qZ`).
pub(super) fn typing_key(count: usize, overflow: bool) -> Option<&'static str> {
    match count {
        0 => None,
        1..=3 if overflow => Some("qD/0qZ"),
        1 => Some("lJ9sZX"),
        2 => Some("rB0CUa"),
        3 => Some("StKThj"),
        _ => Some("Q8lUnE"),
    }
}

/// The sentence of [`typing_key`] with the names filled in, the names in bold runs.
pub(super) fn typing_runs(
    names: &[String],
    overflow: bool,
) -> Option<Vec<(String, Option<Box<str>>)>> {
    let key = typing_key(names.len(), overflow)?;
    let args: Vec<(&str, dc_intl::Arg)> = ["a", "b", "c"]
        .into_iter()
        .zip(names)
        .map(|(name, value)| (name, value.into()))
        .collect();
    Some(dc_intl::format_runs(key, &args))
}

/// `scrollWidth + 56 > width` of 620014's resize check: the hidden full sentence and the 56px of the dots and the
/// gaps against the `typingDots` box.
pub(super) fn typing_overflows(text_width: f32, box_width: f32) -> bool {
    text_width + 56. > box_width
}

thread_local! {
    /// The last resize check of the typing row (620014's `x` state).
    static TYPING_OVERFLOW: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether the typing row's names overflowed at its last layout.
pub(super) fn typing_overflow() -> bool {
    TYPING_OVERFLOW.with(std::cell::Cell::get)
}

/// The row is gone: the next one starts unmeasured, as a newly mounted 620014 does.
pub(super) fn typing_overflow_reset() {
    TYPING_OVERFLOW.with(|known| known.set(false));
}

/// The resize observer of the `typingDots` box: measures the full sentence (`runs`, bold names at 600) in the row's
/// text style against the box and redraws when the outcome changes.
pub(super) fn typing_measure(runs: Vec<(String, Option<Box<str>>)>) -> impl IntoElement {
    gpui::canvas(
        move |bounds, window, _| {
            let style = window.text_style();
            let base = style.font();
            let mut text = String::new();
            let mut spans = Vec::new();
            for (run, tag) in &runs {
                if run.is_empty() {
                    continue;
                }
                text.push_str(run);
                let mut font = base.clone();
                if tag.as_deref() == Some("$b") {
                    font.weight = FontWeight(600.);
                }
                spans.push(gpui::TextRun {
                    len: run.len(),
                    font,
                    color: style.color,
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                });
            }
            let size = style.font_size.to_pixels(window.rem_size());
            let width = window
                .text_system()
                .shape_line(crate::inline::one_line(&text), size, &spans, None)
                .width;
            let overflow = typing_overflows(f32::from(width), f32::from(bounds.size.width));
            if TYPING_OVERFLOW.with(|known| known.replace(overflow)) != overflow {
                window.refresh();
            }
        },
        |_, _, _, _| {},
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn typing_strings_follow_the_count_and_the_fit() {
        let names = |count: usize| -> Vec<String> {
            ["Ann", "Bo", "Cy", "Di"][..count]
                .iter()
                .map(|name| (*name).to_owned())
                .collect()
        };
        let text = |count: usize, overflow: bool| -> Option<String> {
            typing_runs(&names(count), overflow)
                .map(|runs| runs.into_iter().map(|(run, _)| run).collect())
        };
        assert_eq!(text(0, false), None);
        assert_eq!(text(0, true), None);
        assert_eq!(text(1, false).as_deref(), Some("Ann is typing..."));
        assert_eq!(text(2, false).as_deref(), Some("Ann and Bo are typing..."));
        assert_eq!(
            text(3, false).as_deref(),
            Some("Ann, Bo, and Cy are typing...")
        );
        assert_eq!(
            text(4, false).as_deref(),
            Some("Several people are typing...")
        );
        for count in 1..=3 {
            assert_eq!(
                text(count, true).as_deref(),
                Some("Multiple people are typing...")
            );
        }
        // Past three the sentence is already short: the fit does not change it.
        assert_eq!(
            text(4, true).as_deref(),
            Some("Several people are typing...")
        );
        let bold: Vec<String> = typing_runs(&names(2), false)
            .unwrap()
            .into_iter()
            .filter(|(_, tag)| tag.as_deref() == Some("$b"))
            .map(|(run, _)| run)
            .collect();
        assert_eq!(bold, ["Ann", "Bo"]);
        assert!(typing_overflows(145., 200.));
        assert!(!typing_overflows(144., 200.));
    }

    #[test]
    fn countdown_formats_remaining_seconds_and_permission_override() {
        assert_eq!(cooldown_label(0, false), "Slowmode is enabled.");
        assert_eq!(cooldown_label(100, false), "0:00");
        assert_eq!(cooldown_label(61000, false), "1:01");
        assert_eq!(cooldown_label(3661000, false), "1:01:01");
        assert_eq!(cooldown_label(61000, true), "Slowmode Immune");
    }
    #[test]
    fn interval_notice_uses_the_pinned_plural_forms() {
        assert_eq!(
            interval_text(1),
            "Slowmode is enabled. Members can send one message every 1 second."
        );
        assert_eq!(
            interval_text(5),
            "Slowmode is enabled. Members can send one message every 5 seconds."
        );
        assert_eq!(
            interval_text(60),
            "Slowmode is enabled. Members can send one message every 1 minute "
        );
        assert_eq!(
            interval_text(61),
            "Slowmode is enabled. Members can send one message every 1 minute 1 second"
        );
        assert_eq!(
            interval_text(3600),
            "Slowmode is enabled. Members can send one message every 1 hour  "
        );
        assert_eq!(
            interval_text(3661),
            "Slowmode is enabled. Members can send one message every 1 hour 1 minute 1 second"
        );
    }
}

#[cfg(all(test, feature = "capture"))]
mod layout_tests {
    use super::{typing_row_layout, typing_text};
    use gpui::{
        AnyElement, Bounds, Context, IntoElement, Pixels, Render, Window, canvas, div, prelude::*,
        px, size,
    };
    use std::{cell::Cell, rc::Rc};

    type Probe = Rc<Cell<Option<Bounds<Pixels>>>>;

    fn probe(slot: Probe) -> impl IntoElement {
        canvas(move |bounds, _, _| slot.set(Some(bounds)), |_, _, _, _| {})
            .absolute()
            .inset_0()
    }

    struct Footer {
        typing: &'static str,
        text: Probe,
        notice: Probe,
        row: Probe,
    }

    impl Render for Footer {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let typing: AnyElement = div()
                .flex()
                .flex_1()
                .min_w(px(0.))
                .overflow_hidden()
                .items_center()
                .text_size(px(12.))
                .line_height(px(16.))
                .child(
                    div()
                        .relative()
                        .ml(px(24.))
                        .min_w(px(0.))
                        .truncate()
                        .child(typing_text(vec![
                            (self.typing.to_owned(), Some("$b".into())),
                            (" are typing...".to_owned(), None),
                        ]))
                        .child(probe(self.text.clone())),
                )
                .into_any_element();
            let notice: AnyElement = div()
                .flex()
                .ml_auto()
                .overflow_hidden()
                .child(
                    div()
                        .relative()
                        .flex_none()
                        .py(px(3.))
                        .pl(px(8.))
                        .pr(px(16.))
                        .w(px(120.))
                        .child("Slowmode is enabled.")
                        .child(probe(self.notice.clone())),
                )
                .into_any_element();
            div().relative().w(px(500.)).h(px(40.)).pt(px(24.)).child(
                typing_row_layout(Some(typing), Some(notice))
                    .top(px(0.))
                    .child(probe(self.row.clone())),
            )
        }
    }

    fn footer(
        cx: &mut gpui::TestAppContext,
        typing: &'static str,
    ) -> (Bounds<Pixels>, Bounds<Pixels>, Bounds<Pixels>) {
        let (text, notice, row) = (Probe::default(), Probe::default(), Probe::default());
        let view = Footer {
            typing,
            text: text.clone(),
            notice: notice.clone(),
            row: row.clone(),
        };
        cx.open_window(size(px(500.), px(60.)), |_, _| view);
        cx.run_until_parked();
        (
            text.get().expect("typing text laid out"),
            notice.get().expect("notice laid out"),
            row.get().expect("row laid out"),
        )
    }

    #[gpui::test]
    fn a_long_typing_line_is_cut_before_the_slowmode_notice(cx: &mut gpui::TestAppContext) {
        let long = "Anıl, Ayşe, Bartholomew Alexander Montgomery-Fitzgerald and a great many more people are typing for a long time";
        let (text, notice, row) = footer(cx, long);
        assert_eq!(row.size.width, px(500.), "the row spans the footer");
        assert_eq!(row.size.height, px(24.));
        assert_eq!(
            notice.right(),
            row.right(),
            "the notice keeps the right edge"
        );
        assert!(
            text.right() <= notice.left(),
            "the typing text ends before the notice: {text:?} against {notice:?}"
        );
        assert_eq!(
            text.size.height,
            px(16.),
            "the typing text stays on one line"
        );
    }

    #[gpui::test]
    fn a_short_typing_line_leaves_the_notice_at_the_right_edge(cx: &mut gpui::TestAppContext) {
        let (text, notice, row) = footer(cx, "Anıl is typing...");
        assert!(text.right() < notice.left());
        assert_eq!(notice.right(), row.right());
        assert_eq!(text.left(), row.left() + px(16.) + px(24.));
    }
}
