//! Draws generated settings pages. Components and their measurements:
//! switch row `baseSettingWrapper_4Z2WJy` + `container_VhFsFg` (grid of label and control), switch `container_9AraPt`,
//! radio group `group_oJuRbG`, select `selectField_vWC4bk`, slider `slider_OnqacX`, row `baseControlItem_FiiQ6I`.

use super::model::{ButtonKind, Choice, Node, RadioOption, Runs};
use super::voice;
use super::{Root, SANS, button, category_header, color, divider, info_notice, kerning, mask_icon};
use crate::parity::Parity;
use crate::ui::motion;
use gpui::{
    AnyElement, Context, Font, FontWeight, HighlightStyle, IntoElement, Pixels, SharedString,
    StyledText, TextRun, Window, div, font, prelude::*, px, relative,
};

/// The panel's inner width: `panel_nNq2Vb` max-width 696.
pub(super) const PANEL: f32 = 696.;
/// `column-gap` of a horizontal field.
const COLUMN_GAP: f32 = 24.;
/// The Theme fieldset's min-content width (see `render_node`): the Color Themes card's 398.890625 plus its 25px sides.
const THEME_FIELDSET_MIN: f32 = 448.89;
const SWITCH_WIDTH: f32 = 48.;

/// `--custom-description-max-width: 70ch` of a horizontal field, in the description's 14px text.
fn description_max_width(window: &mut Window) -> Pixels {
    measure(window, "0", 14., 400.) * 70.
}

pub(super) fn measure_text(window: &mut Window, text: &str, size: f32, weight: f32) -> Pixels {
    measure(window, text, size, weight)
}

/// The widest line of `text`; a line break ends a line as it does in the page.
/// Results are cached per `(text, size, weight, scale_factor, ui_zoom)` so scrolling long settings pages never
/// re-shapes static labels and descriptions on every frame.
fn measure(window: &mut Window, text: &str, size: f32, weight: f32) -> Pixels {
    use std::cell::RefCell;
    use std::collections::HashMap;
    type MeasureKey = (String, u32, u32, u32, u32);
    thread_local! {
        static CACHE: RefCell<HashMap<MeasureKey, Pixels>> = RefCell::new(HashMap::new());
    }
    if text.contains('\n') {
        return text
            .lines()
            .map(|line| measure(window, line, size, weight))
            .fold(px(0.), Pixels::max);
    }
    if text.is_empty() {
        return px(0.);
    }
    let scale_bits = window.scale_factor().to_bits();
    let zoom_bits = window.ui_zoom().to_bits();
    let size_bits = size.to_bits();
    let weight_bits = weight.to_bits();
    let hit = CACHE.with(|cache| {
        cache
            .borrow()
            .get(&(
                text.to_owned(),
                size_bits,
                weight_bits,
                scale_bits,
                zoom_bits,
            ))
            .copied()
    });
    if let Some(width) = hit {
        return width;
    }
    let mut run_font: Font = font(SANS);
    run_font.weight = FontWeight(weight);
    run_font.features = kerning();
    let run = TextRun {
        len: text.len(),
        font: run_font,
        color: gpui::black(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let width = window
        .text_system()
        .shape_line(SharedString::from(text.to_owned()), px(size), &[run], None)
        .width;
    CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        if cache.len() >= 4096 {
            cache.clear();
        }
        cache.insert(
            (
                text.to_owned(),
                size_bits,
                weight_bits,
                scale_bits,
                zoom_bits,
            ),
            width,
        );
    });
    width
}

/// Max-content and min-content widths of a label column: the title line and the description as one line,
/// and the widest single word of either.
pub(super) fn label_extent(
    window: &mut Window,
    label: &str,
    badge: bool,
    description: Runs,
) -> (Pixels, Pixels) {
    let text: String = description.iter().map(|(part, _)| *part).collect();
    let description_cap = description_max_width(window);
    // The NEW badge: 8px gap, 8px padding each side around 12px semibold text.
    let badge_width = if badge {
        px(8. + 16.) + measure(window, badge_text(label), 12., 600.)
    } else {
        px(0.)
    };
    let widest = measure(window, label, 16., 500.)
        .max(measure(window, &text, 14., 400.).min(description_cap));
    let max_content = (measure(window, label, 16., 500.) + badge_width).max(widest);
    let mut min_content = badge_width;
    for word in label.split_whitespace() {
        min_content = min_content.max(measure(window, word, 16., 500.));
    }
    for word in text.split_whitespace() {
        min_content = min_content.max(measure(window, word, 14., 400.));
    }
    (max_content, min_content)
}

/// Chromium's sizing of two `auto` grid tracks: each starts at min-content, free space first grows them to
/// max-content, then whatever remains is split evenly. Returns the label track's width.
pub(super) fn label_track(available: f32, label: (Pixels, Pixels), control: f32) -> f32 {
    let (label_max, label_min) = (f32::from(label.0), f32::from(label.1));
    let mut free = available - label_min - control;
    if free <= 0. {
        return label_min;
    }
    let grow = free.min(label_max - label_min).max(0.);
    free -= grow;
    label_min + grow + free / 2.
}

/// The Voice & Video sounds list and how many of its nodes (four switches, three rules) show before its accordion.
/// How tall a select's open list gets before it scrolls (the language list has 31 rows). The official list's own
/// limit is not in the extracted dom; this holds eight rows.
const SELECT_LIST_MAX: f32 = 336.;
const VOICE_SOUNDS_LIST: &str = "voice_and_video_sounds_list";
const SOUNDS_SHOWN_NODES: usize = 7;

pub(super) fn runs_text(runs: Runs, base: &str) -> impl IntoElement {
    let mut text = String::new();
    let mut links = Vec::new();
    // The links in the text of the row being built, as ranges and as their words, for the clicks.
    let mut ranges = Vec::new();
    let mut words: Vec<&'static str> = Vec::new();
    // A part that starts with U+0002 is bold (`<strong>` in the official strings: "Compact", "Chat Message Display").
    let english: Vec<(&'static str, dc_intl::parts::Style)> = runs
        .iter()
        .map(|(part, link)| match part.strip_prefix('\u{2}') {
            Some(rest) => (rest, dc_intl::parts::Style::Bold),
            None if *link => (*part, dc_intl::parts::Style::Link),
            None => (*part, dc_intl::parts::Style::Plain),
        })
        .collect();
    // The links keep their English words for the clicks, in their order.
    let mut english_links = english
        .iter()
        .filter(|(_, style)| *style == dc_intl::parts::Style::Link)
        .map(|(part, _)| *part);
    for (part, style) in dc_intl::parts::parts(&english) {
        let start = text.len();
        let (link, bold) = (
            style == dc_intl::parts::Style::Link,
            style == dc_intl::parts::Style::Bold,
        );
        text.push_str(&part);
        if link {
            ranges.push(start..text.len());
            words.push(english_links.next().unwrap_or_default());
            links.push((
                start..text.len(),
                HighlightStyle {
                    color: Some(color("--text-link").into()),
                    ..HighlightStyle::default()
                },
            ));
        } else if bold {
            links.push((
                start..text.len(),
                HighlightStyle {
                    font_weight: Some(FontWeight(600.)),
                    ..HighlightStyle::default()
                },
            ));
        }
    }
    let styled = StyledText::new(text.clone()).with_highlights(links);
    let body: AnyElement = match super::actions::link_context() {
        Some((root, key)) if !ranges.is_empty() => gpui::InteractiveText::new(
            SharedString::from(format!("link-{key}-{}", text.len())),
            styled,
        )
        .on_click(ranges, move |index, _, cx| {
            let word = words[index];
            let _ = root.update(cx, |this, cx| {
                this.settings_link_clicked(key, word, cx);
                cx.notify();
            });
        })
        .into_any_element(),
        _ => styled.into_any_element(),
    };
    div()
        .text_size(px(14.))
        .line_height(px(18.))
        .text_color(color(base))
        .child(body)
}

/// The badge beside a row's title: NEW, and BETA for Show Favorites server (`badge: "beta"`, module 158935 `ne`).
fn badge_text(label: &str) -> &'static str {
    if label == "Show Favorites server" {
        "BETA"
    } else {
        dc_intl::tr("NEW")
    }
}

pub(super) fn label_block(label: &'static str, badge: bool, description: Runs) -> gpui::Div {
    label_block_capped(label, badge, description, None)
}

fn label_block_capped(
    label: &'static str,
    badge: bool,
    description: Runs,
    cap: Option<Pixels>,
) -> gpui::Div {
    label_block_with(label, badge, description, cap, None)
}

/// A switch's title line is the `<label for>` of its checkbox (`label_VhFsFg`, `cursor: pointer` in
/// voice-video-darker-cozy): a press on the line, as wide as the label column, flips the switch. The description
/// under it is not part of the label.
fn label_block_toggling(
    label: &'static str,
    badge: bool,
    description: Runs,
    cap: Option<Pixels>,
    toggle: (&'static str, bool),
    cx: &mut Context<Root>,
) -> gpui::Div {
    let (key, on) = toggle;
    let title = div()
        .id(SharedString::from(format!("switch-label-{key}")))
        .cursor_pointer()
        .on_click(cx.listener(move |this, _, _, cx| {
            this.setting_choices.insert(key, Choice::On(!on));
            this.voice_setting_changed(key);
            #[cfg(windows)]
            if super::clips::is_clips_setting(key) {
                this.clips_sync_capture(cx);
            }
            cx.notify();
        }));
    label_block_with(label, badge, description, cap, Some(title))
}

fn label_block_with(
    label: &'static str,
    badge: bool,
    description: Runs,
    cap: Option<Pixels>,
    title: Option<gpui::Stateful<gpui::Div>>,
) -> gpui::Div {
    let line = div()
        .flex()
        .items_center()
        .gap(px(8.))
        .child(
            div()
                .text_size(px(16.))
                .line_height(px(20.))
                .font_weight(FontWeight(500.))
                .text_color(color("--text-strong"))
                .child(dc_intl::tr(label)),
        )
        .when(badge, |this| this.child(super::badge(badge_text(label))));
    let line = match title {
        Some(title) => title.child(line).into_any_element(),
        None => line.into_any_element(),
    };
    div()
        .flex()
        .flex_col()
        .gap(px(4.))
        .min_w(px(0.))
        .child(line)
        .when(!description.is_empty(), |this| {
            this.child(
                div()
                    .when_some(cap, |this, cap| this.max_w(cap))
                    .child(runs_text(description, "--text-subtle")),
            )
        })
}

/// `switchIndicator_9AraPt`: 48 by 24, the 16px thumb inside a 24px box that sits at 1px or 24px.
fn switch(
    id: SharedString,
    on: bool,
    disabled: bool,
    cx: &mut Context<Root>,
    key: &'static str,
) -> impl IntoElement {
    // Module 489718: the thumb slides (and stretches) and the colours run over 300 ms, from the switch's own state.
    let reduced = motion::reduced();
    let state = motion::controls::switch_state(&id, on, reduced);
    let thumb = motion::controls::thumb(state, on, reduced);
    let background = motion::controls::switch_background(
        state,
        color("--input-background-default"),
        color("--switch-background-active"),
        color("--background-brand"),
    );
    div()
        .id(id)
        .flex_none()
        .relative()
        .w(px(SWITCH_WIDTH))
        .h(px(24.))
        .rounded(px(16.))
        .border_1()
        .border_color(color("--input-border-default"))
        .bg(background)
        // `disabled_9AraPt`: half opacity, no clicks.
        .when(disabled, |this| this.opacity(0.5))
        .when(!disabled, |this| {
            this.cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.setting_choices.insert(key, Choice::On(!on));
                    this.voice_setting_changed(key);
                    #[cfg(windows)]
                    if super::clips::is_clips_setting(key) {
                        this.clips_sync_capture(cx);
                    }
                    cx.notify();
                }))
        })
        .child(
            div()
                .absolute()
                .top(px(3. + (thumb.y - 4.) as f32))
                .left(px(3. + 24. * thumb.travel as f32 + (thumb.x - 4.) as f32))
                .w(px(thumb.width as f32))
                .h(px(thumb.height as f32))
                .rounded(px(thumb.radius as f32))
                .bg(gpui::white())
                .children(switch_icon(on)),
        )
}

/// The mark in a switch's thumb when "Show on/off indicators" is on: 16px, `--switch-thumb-icon-default` off and
/// `--switch-thumb-icon-active` on (module 489718, `hasIcon`).
fn switch_icon(on: bool) -> Option<AnyElement> {
    super::client_theme::switch_icons().then(|| {
        super::mask_icon(
            if on {
                "switch_icon_on"
            } else {
                "switch_icon_off"
            },
            16.,
            if on {
                "--switch-thumb-icon-active"
            } else {
                "--switch-thumb-icon-default"
            },
        )
        .into_any_element()
    })
}

/// The same switch for a row that is not one of the generated pages' keys (a server in a list): the click calls back.
pub(super) fn plain_switch(
    id: SharedString,
    on: bool,
    changed: impl Fn(&mut Root, bool) + 'static,
    cx: &mut Context<Root>,
) -> impl IntoElement {
    let reduced = motion::reduced();
    let state = motion::controls::switch_state(&id, on, reduced);
    let thumb = motion::controls::thumb(state, on, reduced);
    let background = motion::controls::switch_background(
        state,
        color("--input-background-default"),
        color("--switch-background-active"),
        color("--background-brand"),
    );
    div()
        .id(id)
        .flex_none()
        .relative()
        .w(px(SWITCH_WIDTH))
        .h(px(24.))
        .rounded(px(16.))
        .border_1()
        .border_color(color("--input-border-default"))
        .bg(background)
        .cursor_pointer()
        .on_click(cx.listener(move |this, _, _, cx| {
            changed(this, !on);
            cx.notify();
        }))
        .child(
            div()
                .absolute()
                .top(px(3. + (thumb.y - 4.) as f32))
                .left(px(3. + 24. * thumb.travel as f32 + (thumb.x - 4.) as f32))
                .w(px(thumb.width as f32))
                .h(px(thumb.height as f32))
                .rounded(px(thumb.radius as f32))
                .bg(gpui::white())
                .children(switch_icon(on)),
        )
}

/// `plain_switch` that can be disabled (`disabled_9AraPt`: half opacity, no clicks) and hands the context on.
pub(in crate::ui) fn plain_switch_with(
    id: SharedString,
    on: bool,
    disabled: bool,
    changed: impl Fn(&mut Root, bool, &mut Context<Root>) + 'static,
    cx: &mut Context<Root>,
) -> impl IntoElement {
    let reduced = motion::reduced();
    let state = motion::controls::switch_state(&id, on, reduced);
    let thumb = motion::controls::thumb(state, on, reduced);
    let background = motion::controls::switch_background(
        state,
        color("--input-background-default"),
        color("--switch-background-active"),
        color("--background-brand"),
    );
    div()
        .id(id)
        .flex_none()
        .relative()
        .w(px(SWITCH_WIDTH))
        .h(px(24.))
        .rounded(px(16.))
        .border_1()
        .border_color(color("--input-border-default"))
        .bg(background)
        .when(disabled, |this| this.opacity(0.5))
        .when(!disabled, |this| {
            this.cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    changed(this, !on, cx);
                    cx.notify();
                }))
        })
        .child(
            div()
                .absolute()
                .top(px(3. + (thumb.y - 4.) as f32))
                .left(px(3. + 24. * thumb.travel as f32 + (thumb.x - 4.) as f32))
                .w(px(thumb.width as f32))
                .h(px(thumb.height as f32))
                .rounded(px(thumb.radius as f32))
                .bg(gpui::white())
                .children(switch_icon(on)),
        )
}

/// `radioIndicator_oJuRbG`: a 20px ring, 2px stroke, with a fill and an 8px dot that grow in and out (the
/// `fillIn`, `dotIn`, `fillOut` and `dotOut` keyframes, in `motion::controls`).
pub(crate) fn radio_dot(selected: bool) -> impl IntoElement {
    use gpui::InteractiveElement as _;
    let ring_border = color("--radio-border-selected-default");
    let ring_background = color("--radio-background-selected-default");
    div()
        .id("radio-indicator")
        .relative()
        .flex_none()
        .size(px(20.))
        .rounded_full()
        .border_2()
        .border_color(color("--radio-border-default"))
        .bg(color("--radio-background-default"))
        // `.radioGroupOption:not([data-selected]):hover .outerRadioBase` (311913), read on the indicator itself.
        .when(!selected, |this| {
            this.hover(|style| {
                style
                    .bg(color("--radio-background-hover"))
                    .border_color(color("--radio-border-hover"))
            })
        })
        .flex()
        .items_center()
        .justify_center()
        // The fill covers the ring while it is chosen, so the ring itself is not drawn under it.
        .style_transition(move |style, id, _, _| {
            let fill = motion::controls::radio_fill(id ^ 0x21, selected);
            if selected && fill.opacity >= 1. && fill.scale >= 1. {
                style.border_color = Some(gpui::transparent_black());
                style.background = Some(gpui::Fill::Color(gpui::transparent_black().into()));
            }
        })
        .child(
            div()
                .id("radio-fill")
                .absolute()
                .left(px(-2.))
                .top(px(-2.))
                .size(px(20.))
                .rounded_full()
                .border_2()
                .border_color(ring_border)
                .bg(ring_background)
                .style_transition(move |style, id, _, _| {
                    style.opacity = Some(motion::controls::radio_fill(id, selected).opacity);
                })
                .paint_scale_with(move |id, _| {
                    (
                        motion::controls::radio_fill(id, selected).scale,
                        gpui::point(0.5, 0.5),
                    )
                }),
        )
        .child(
            div()
                .id("radio-dot")
                .size(px(8.))
                .rounded_full()
                .bg(color("--radio-thumb-background-active"))
                .style_transition(move |style, id, _, _| {
                    style.opacity = Some(motion::controls::radio_dot(id, selected).opacity);
                })
                .paint_scale_with(move |id, _| {
                    (
                        motion::controls::radio_dot(id, selected).scale,
                        gpui::point(0.5, 0.5),
                    )
                }),
        )
}

/// `selectField_vWC4bk`: 40 tall with a 1px border, the value 13px in, a 20px chevron 8px from the right.
fn select_field(value: &'static str, width: Option<f32>) -> gpui::Div {
    select_field_open(value, width, false)
}

/// The field, its border brand and its chevron turned up while its list is open (`isOpen_vWC4bk`).
pub(super) fn select_field_open(
    value: impl Into<SharedString>,
    width: Option<f32>,
    open: bool,
) -> gpui::Div {
    select_field_led(value, width, open, None)
}

/// The same field with a leading picture before the text (the DM permissions server select shows the chosen
/// server's icon, the Discord mark for "All servers": a 24px tile 8px in, the text 8px after it).
pub(super) fn select_field_led(
    value: impl Into<SharedString>,
    width: Option<f32>,
    open: bool,
    leading: Option<AnyElement>,
) -> gpui::Div {
    let led = leading.is_some();
    div()
        .flex_none()
        .when_some(width, |this, width| this.w(px(width)))
        .when(width.is_none(), |this| this.w_full())
        .h(px(40.))
        .rounded(px(8.))
        .border_1()
        .border_color(if open {
            color("--text-brand")
        } else {
            color("--input-border-default")
        })
        .bg(color("--input-background-default"))
        .flex()
        .items_center()
        .children(leading.map(|picture| div().flex_none().ml(px(7.)).child(picture)))
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .pl(px(if led { 8. } else { 12. }))
                .text_size(px(16.))
                .line_height(px(20.))
                .text_color(color("--text-strong"))
                .child(value.into()),
        )
        .child(
            div()
                .flex_none()
                .w(px(36.))
                .pr(px(4.))
                .flex()
                .items_center()
                .justify_center()
                .child(
                    mask_icon("settings_select_chevron", 20., "--text-strong").when(open, |this| {
                        this.with_transformation(gpui::Transformation::rotate(gpui::percentage(
                            0.5,
                        )))
                    }),
                ),
        )
}

/// One row of a select's open list: the option's index, its label, and what stands before and after it.
struct OptionRow {
    index: usize,
    label: SharedString,
    leading: Option<AnyElement>,
    trailing: Option<SharedString>,
}

/// Selects that open, as module 158935's `r2` lists its options: the key, the key its open state is kept under in
/// `setting_choices`, and the labels in order. The rest still show the captured value only.
const SELECT_OPTIONS: &[(&str, &str, &[&str])] = &[
    (
        "voice_noise_suppression_setting",
        "voice_noise_suppression_setting/open",
        &["DeepFilterNet", "Standard", "None"],
    ),
    // Module 158935 `nu`: `render_spoilers` ON_CLICK, ALWAYS, IF_MODERATOR.
    (
        "chat_spoilers_show_spoilers",
        "chat_spoilers_show_spoilers/open",
        &["On click", "Always", "On servers I moderate"],
    ),
    // Module 158935 `vV`: `W.range(1, 11)` (lodash: 1 to 10) minutes, "{minutes} minute(s)" (string `iXLF9W`).
    (
        "mobile_notification_delay",
        "mobile_notification_delay/open",
        &[
            "1 minute",
            "2 minutes",
            "3 minutes",
            "4 minutes",
            "5 minutes",
            "6 minutes",
            "7 minutes",
            "8 minutes",
            "9 minutes",
            "10 minutes",
        ],
    ),
    // `ex`: `roleStyle` username, dot, hidden.
    (
        "role_style",
        "role_style/open",
        &["In names", "Next to names", "Don't show role colors"],
    ),
    // Language & Time: the 31 languages, the account's `localization.locale` (`dc_proto::settings::LOCALES`).
    (
        "language_select_setting",
        "language_select_setting/open",
        super::languages::NAMES,
    ),
    // Game Overlay's voice widget (module 158935 `pH`, `pY`, `pW`): `OverlayStoreV2` (`overlay_page`).
    (
        "overlay_voice_widget_avatar_size",
        "overlay_voice_widget_avatar_size/open",
        &["Large", "Small"],
    ),
    (
        "overlay_voice_widget_display_names",
        "overlay_voice_widget_display_names/open",
        &["Always", "Only While Speaking", "Never"],
    ),
    (
        "overlay_voice_widget_display_users",
        "overlay_voice_widget_display_users/open",
        &["Always", "Only While Speaking"],
    ),
    // Notifications: reaction notification level ("All Messages", "Only Direct Messages", "Never").
    (
        "reaction_notifications",
        "reaction_notifications/open",
        &["All Messages", "Only Direct Messages", "Never"],
    ),
    // `ef`: `officialMessageStyle` default, no_text_color, no_gradient, hidden.
    (
        "official_message_style",
        "official_message_style/open",
        &[
            "Default",
            "No text color",
            "No background color",
            "No styling",
        ],
    ),
];

/// Noise Suppression's description names what runs. The official one says "Powered by Krisp", which cannot run here;
/// DeepFilterNet, which does, is named in the same design.
const NOISE_DESCRIPTION: Runs = &[
    ("Reduces background noise from your mic. Powered by ", false),
    ("DeepFilterNet", true),
    (".", false),
];

/// The select's option index as the processors take it: Krisp, Standard, None.
pub(super) fn suppression(index: usize) -> dc_voice::Suppression {
    match index {
        0 => dc_voice::Suppression::DeepFilterNet,
        1 => dc_voice::Suppression::Standard,
        _ => dc_voice::Suppression::None,
    }
}

/// cloudcord's own switch under Echo Cancellation, not in the official client (`dc_voice`'s `dereverb.rs`). The generated pages stay as captured; it is drawn after the row it follows.
pub(in crate::ui) const ROOM_ECHO_KEY: &str = "gravecord_reduce_room_echo";
#[cfg(test)]
const ROOM_ECHO_AFTER: &str = "voice_echo_cancellation_setting";
pub(super) static ROOM_ECHO: Node = Node::Switch {
    key: ROOM_ECHO_KEY,
    label: "Reduce Room Echo",
    badge: false,
    description: &[(
        "Takes the echo of your room off your voice, so you don't sound far away in a bare room.",
        false,
    )],
    on: false,
};

/// `slider_OnqacX hasMarks_OnqacX`: marks above a 4px bar at 34px, the 16px grabber centred on the bar.
/// A slider mark in the current locale: seconds through `pyvjRp` (the toast duration's `onMarkerRender`), words
/// through their message ("Slower", "Faster"); sizes and percentages are written as numbers in every locale.
pub(super) fn mark_text(text: &str) -> String {
    if let Some(seconds) = text.strip_suffix('s').and_then(|n| n.parse::<f64>().ok()) {
        return dc_intl::format("pyvjRp", &[("seconds", dc_intl::Arg::Num(seconds))]);
    }
    if !text.is_empty() && text.chars().all(char::is_alphabetic) {
        return dc_intl::tr(text).to_owned();
    }
    text.to_owned()
}

/// The Zoom level note (`x9PK/3` with `modKey`, "ctrl" on Windows as captured): a message with a value, which the
/// literal lookup of the generated page cannot translate. Made once per locale.
pub(super) fn zoom_description() -> Runs {
    static MADE: std::sync::Mutex<Option<(u64, Runs)>> = std::sync::Mutex::new(None);
    let generation = dc_intl::generation();
    let Ok(mut made) = MADE.lock() else {
        return &[];
    };
    if let Some((at, runs)) = *made
        && at == generation
    {
        return runs;
    }
    let text: &'static str = Box::leak(
        dc_intl::format(
            "x9PK/3",
            &[(
                "modKey",
                dc_intl::Arg::Str(std::borrow::Cow::Borrowed("ctrl")),
            )],
        )
        .into_boxed_str(),
    );
    let runs: Runs = Box::leak(Box::new([(text, false)]));
    *made = Some((generation, runs));
    runs
}

pub(super) fn slider(
    marks: &'static [(&'static str, f32)],
    default_mark: Option<usize>,
    value: f32,
    width: f32,
) -> impl IntoElement {
    let track = width - 10.;
    let last = marks.len().saturating_sub(1);
    // Without marks the slider is 24 tall and the bar sits at its middle.
    let offset = if marks.is_empty() { 0. } else { 24. };
    div()
        .relative()
        .h(px(24. + offset))
        .w_full()
        .children(marks.iter().enumerate().map(|(index, (text, at))| {
            let x = 5. + track * at;
            let label_color = if Some(index) == default_mark {
                "--text-feedback-positive"
            } else {
                "--text-subtle"
            };
            // The first and last labels are pulled in so they end at the track's edges.
            let shift = if index == 0 {
                0.5
            } else if index == last {
                -0.5
            } else {
                0.
            };
            div()
                .absolute()
                .top_0()
                .left(px(x - 12.))
                .w(px(24.))
                .h(px(48.))
                .flex()
                .flex_col()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .relative()
                        .left(relative(shift))
                        .pl(px(1.))
                        .text_size(px(12.))
                        .line_height(px(16.))
                        .font_weight(FontWeight(500.))
                        .text_color(color(label_color))
                        .whitespace_nowrap()
                        .child(mark_text(text)),
                )
                .child(
                    div()
                        .w(px(2.))
                        .h(px(24.))
                        .rounded(px(12.))
                        .bg(color("--slider-track-background")),
                )
        }))
        .child(
            div()
                .absolute()
                .top(px(10. + offset))
                .left_0()
                .w_full()
                .h(px(4.))
                .rounded(px(4.))
                .overflow_hidden()
                .bg(color("--slider-track-background"))
                .child(
                    div()
                        .h_full()
                        .w(px(5. + track * value))
                        .border_1()
                        .border_color(gpui::hsla(0., 0., 1., 0.1))
                        .bg(color("--background-brand")),
                ),
        )
        .child(
            div()
                .absolute()
                .top(px(4. + offset))
                .left(px(5. + track * value - 8.))
                .size(px(16.))
                .rounded_full()
                .border_1()
                .border_color(color("--border-normal"))
                .bg(gpui::white()),
        )
}

impl Root {
    /// A select that opens: the field, and under it while open, `selectDropdown_vWC4bk`'s list (rows 40 tall in 4px
    /// of padding, the chosen one ticked), measured in `design/dom/settings/voice-video-noise-open-darker-cozy.json`.
    fn settings_select(
        &self,
        key: &'static str,
        captured: &'static str,
        width: Option<f32>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if key == super::prefs::LANGUAGE {
            return self.language_select(captured, width, cx);
        }
        if key == super::privacy::GUILD_SELECTOR {
            let (labels, current) = self.guild_selector();
            return self.select_with_list(
                key,
                super::privacy::GUILD_SELECTOR_OPEN,
                &labels,
                current,
                captured,
                width,
                cx,
            );
        }
        let Some((_, open_key, options)) =
            SELECT_OPTIONS.iter().find(|(select, ..)| *select == key)
        else {
            return select_field(captured, width).into_any_element();
        };
        let open_key: &'static str = open_key;
        let options: &'static [&'static str] = options;
        let current = options
            .iter()
            .position(|option| *option == captured)
            .unwrap_or(0);
        let labels: Vec<SharedString> = options
            .iter()
            .map(|option| dc_intl::tr(option).into())
            .collect();
        self.select_with_list(key, open_key, &labels, current, captured, width, cx)
    }

    /// The field and its open list for any options: `key` holds the chosen index and `open_key` whether the list is
    /// open, both in `setting_choices`. `current` is the index shown until one is chosen.
    #[allow(clippy::too_many_arguments)]
    pub(in crate::ui) fn select_with_list(
        &self,
        key: &'static str,
        open_key: &'static str,
        options: &[SharedString],
        current: usize,
        captured: &'static str,
        width: Option<f32>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let rows = options
            .iter()
            .enumerate()
            .map(|(index, option)| OptionRow {
                index,
                label: option.clone(),
                leading: None,
                trailing: None,
            })
            .collect();
        self.select_with_rows((key, open_key), rows, current, captured, width, cx)
    }

    /// The Language select (module 172471): the enabled locales sorted by their own name, lower-cased (module 226536
    /// `getAvailableLocales`), each with its flag (module 579832, the fallback 432706) and, at the right, its name in
    /// the current language (`localizedName`, the message keyed by the locale's code).
    fn language_select(
        &self,
        captured: &'static str,
        width: Option<f32>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let locales = dc_proto::settings::LOCALES;
        let names = super::languages::NAMES;
        let mut order: Vec<usize> = (0..locales.len()).collect();
        order.sort_by_key(|index| names[*index].to_lowercase());
        let rows =
            order
                .into_iter()
                .map(|index| {
                    let code = locales[index];
                    let flag = self.images.get(&super::languages::flag_key(code)).cloned();
                    OptionRow {
                        index,
                        label: names[index].into(),
                        // `leading_o2hjBM`: a 32px box 8px into the row's padding; `flag_ykCVnh`: the 27 x 18 picture
                        // with 8px either side, centred in it.
                        leading: Some(
                            div()
                                .flex_none()
                                .size(px(32.))
                                .ml(px(-8.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(div().flex_none().mx(px(8.)).w(px(27.)).h(px(18.)).children(
                                    flag.map(|flag| gpui::img(flag).w(px(27.)).h(px(18.))),
                                ))
                                .into_any_element(),
                        ),
                        trailing: Some(dc_intl::localized_locale_name(code).into()),
                    }
                })
                .collect();
        self.select_with_rows(
            (super::prefs::LANGUAGE, "language_select_setting/open"),
            rows,
            0,
            captured,
            width,
            cx,
        )
    }

    /// The field and its open list of `rows` (in the order the list shows them); `keys` are the select's key and the
    /// key of its open state.
    fn select_with_rows(
        &self,
        (key, open_key): (&'static str, &'static str),
        rows: Vec<OptionRow>,
        current: usize,
        captured: &'static str,
        width: Option<f32>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let chosen = self.choice_index(key, current);
        let label = rows
            .iter()
            .find(|row| row.index == chosen)
            .map(|row| row.label.clone())
            .unwrap_or_else(|| captured.into());
        let open = self.choice_on(open_key, false);
        let rows: Vec<AnyElement> = rows
            .into_iter()
            .map(|row| {
                let OptionRow {
                    index,
                    label: option,
                    leading,
                    trailing,
                } = row;
                div()
                    .id(SharedString::from(format!("{key}-option-{index}")))
                    .flex_none()
                    .h(px(40.))
                    .pl(px(8.))
                    .pr(px(4.))
                    .rounded(px(4.))
                    .cursor_pointer()
                    .hover(|style| style.bg(color("--background-mod-normal")))
                    .flex()
                    .items_center()
                    // `option_o2hjBM`: leading, label and trailing 4px apart.
                    .when_some(leading, |this, leading| {
                        this.child(leading).child(div().w(px(4.)))
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_size(px(16.))
                            .line_height(px(20.))
                            .text_color(color("--text-strong"))
                            .child(option),
                    )
                    // `localizedName_ykCVnh`: 14px, normal weight, on a 20px line.
                    .when_some(trailing, |this, trailing| {
                        this.child(
                            div()
                                .flex_none()
                                .ml(px(4.))
                                .text_size(px(14.))
                                .line_height(px(20.))
                                .text_color(color("--text-strong"))
                                .child(trailing),
                        )
                    })
                    .when(index == chosen, |this| {
                        this.child(div().p(px(4.)).child(super::super::icon(
                            "select_check",
                            20.,
                            "--text-strong",
                        )))
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.setting_choices.insert(key, Choice::Index(index));
                        this.setting_choices.insert(open_key, Choice::On(false));
                        this.voice_setting_changed(key);
                        cx.notify();
                    }))
                    .into_any_element()
            })
            .collect();
        div()
            .relative()
            .flex_none()
            .child(
                select_field_led(
                    label,
                    width,
                    open,
                    (key == super::privacy::GUILD_SELECTOR && chosen == 0).then(|| {
                        div()
                            .size(px(24.))
                            .rounded(px(6.))
                            .bg(color("--control-primary-background-default"))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(mask_icon("sb_discord", 18., "--white"))
                            .into_any_element()
                    }),
                )
                .id(SharedString::from(format!("{key}-field")))
                .relative()
                .child(self.anchor_probe(&format!("{key}-field")))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    let next = !open;
                    this.setting_choices.insert(open_key, Choice::On(next));
                    if next && let Some(settings) = this.settings.as_ref() {
                        settings
                            .select_scroll
                            .set_offset(gpui::point(px(0.), px(0.)));
                    }
                    cx.notify();
                })),
            )
            .when(open, |this| {
                let anchor_key = format!("{key}-field");
                let scrollable = (rows.len() as f32) * 40. > SELECT_LIST_MAX;
                let scroll = self.settings.as_ref().map(|s| s.select_scroll.clone());
                let est_h = ((rows.len() as f32) * 40. + 10.).min(SELECT_LIST_MAX + 10.);
                let flip_up = self
                    .tip_anchors
                    .borrow()
                    .get(anchor_key.as_str())
                    .copied()
                    .is_some_and(|b| {
                        let below = self.viewport.1 - f32::from(b.bottom()) - 12.;
                        below < est_h && f32::from(b.top()) - 12. > below
                    });
                this.child(
                    gpui::deferred(
                        super::super::keyboard::outside(
                            div().id(SharedString::from(format!("{key}-list"))),
                            super::super::keyboard::Layer::SettingsSelect,
                            cx,
                        )
                        .occlude()
                        .absolute()
                        .when(!flip_up, |d| d.top(px(44.)))
                        .when(flip_up, |d| d.bottom(px(44.)))
                        .left_0()
                        .right_0()
                        .p(px(4.))
                        .rounded(px(8.))
                        .border_1()
                        .border_color(color("--border-subtle"))
                        .bg(color("--background-surface-higher"))
                        .shadow(vec![gpui::BoxShadow {
                            color: gpui::hsla(0., 0., 0., 0.16),
                            offset: gpui::point(px(0.), px(2.)),
                            blur_radius: px(8.),
                            spread_radius: px(0.),
                            inset: false,
                        }])
                        // `listBox_b5PEJH` (`475825.Ei`, `auto_tqapBM`).
                        .child(
                            div()
                                .relative()
                                .w_full()
                                .child(
                                    div()
                                        .id(SharedString::from(format!("{key}-rows")))
                                        .w_full()
                                        .when(scrollable, |list| {
                                            list.pr(px(crate::ui::scrollbar::AUTO.gutter))
                                        })
                                        .flex()
                                        .flex_col()
                                        .max_h(px(SELECT_LIST_MAX))
                                        .overflow_y_scroll()
                                        .when_some(scroll.as_ref(), |list, handle| {
                                            list.track_scroll(handle)
                                        })
                                        .children(rows),
                                )
                                .when_some(scroll.filter(|_| scrollable), |box_, handle| {
                                    box_.child(super::auto_scrollbar(handle))
                                }),
                        ),
                    )
                    .with_priority(2),
                )
            })
            .into_any_element()
    }

    /// What a page shows: the user's choice, else the account's own value for a proto preference, else the capture's.
    fn choice_on(&self, key: &'static str, captured: bool) -> bool {
        self.pref_on(key, captured)
    }

    fn choice_index(&self, key: &'static str, captured: usize) -> usize {
        if let Some(index) = self.notification_page_index(key) {
            return index;
        }
        if let Some(index) = self.overlay_index(key) {
            return index;
        }
        self.pref_index(key, captured)
    }

    /// One node, with the 8px vertical padding every `baseSettingWrapper` keeps.
    pub(super) fn render_node(
        &self,
        node: &'static Node,
        width: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if let Some(row) = self.overlay_row(node, width, window, cx) {
            return row;
        }
        match node {
            Node::Category {
                key,
                title,
                group,
                legend,
                split,
                gap,
                description,
                children,
            } => {
                // The Theme `<fieldset>` is as wide as its widest content, never narrower (a fieldset's
                // `min-inline-size: min-content`): the 200% capture shows it 897.78 device px = 448.890625 css wide
                // in a 323px column, its right side clipped by the panel (`dom/zoom/settings-appearance-200-*`).
                let fieldset = *key == "appearance_theme_fieldset";
                let width = if fieldset {
                    width.max(THEME_FIELDSET_MIN)
                } else {
                    width
                };
                let column = if *split { (width - 16.) / 2. } else { width };
                // Each row keeps its official key as its id, the anchor the subnav and search scroll to.
                // Rows the generated page lacks go after the row they follow; rows whose predicate fails are left out.
                let mut shown: Vec<&'static Node> = Vec::new();
                for child in children.iter() {
                    shown.push(child);
                    shown.extend(self.voice_rows_after(child.key()));
                }
                shown.retain(|child| {
                    self.voice_row_shown(child.key()) && self.appearance_row_shown(child.key())
                });
                let rows: Vec<AnyElement> = shown
                    .into_iter()
                    .map(|child| {
                        super::actions::link_owner(cx.entity().downgrade(), child.key());
                        // The sensitivity row is drawn whole now; its captured height no longer holds its place.
                        let padded = (child.key() != voice::SENSITIVITY
                            && child.key() != super::content_filters::FILTERS
                            && child.key() != super::connections::ADD
                            && child.key() != super::connections::ACCOUNTS
                            && child.key() != super::connections::APPS
                            && child.key() != super::privacy::ACTIVITY_GUILDS
                            && child.key() != super::keybinds::CUSTOM)
                            .then(|| super::pages::padded(child.key()))
                            .flatten();
                        div()
                            .parity(child.key())
                            .id(SharedString::from(child.key()))
                            .when(*split, |this| this.flex_1().min_w(px(0.)))
                            .when_some(padded, |this, height| this.min_h(px(height)))
                            .flex()
                            .flex_col()
                            .child(self.render_node(child, column, window, cx))
                            .into_any_element()
                    })
                    .collect();
                div()
                    .flex()
                    .flex_col()
                    .when(fieldset, |this| this.w(px(width)).flex_none())
                    .children(title.map(|title| {
                        super::actions::link_owner(cx.entity().downgrade(), key);
                        let marker = self
                            .anchor_probe(format!("settings-marker:{key}"))
                            .into_any_element();
                        let header = category_header(
                            title,
                            self.detect_description(key, description),
                            Some(marker),
                        );
                        // `useHeaderDecoration`: the App Icon header carries its buttons at the right.
                        if *key == super::keybinds::CATEGORY {
                            // `useHeaderDecoration`: the Add a Keybind button at the right of the header.
                            div()
                                .relative()
                                // The description stops before the button (`system.json`: 517px wide).
                                .child(div().max_w(px(517.)).child(header))
                                .child(
                                    div()
                                        .absolute()
                                        .top(px(16.))
                                        .right_0()
                                        .child(self.kb_add_button(cx)),
                                )
                                .into_any_element()
                        } else if *key == "appearance_in_app_icon_category" {
                            div()
                                .relative()
                                .child(header)
                                .child(
                                    div()
                                        .absolute()
                                        .top(px(7.))
                                        .right_0()
                                        .child(self.app_icon_buttons(cx)),
                                )
                                .into_any_element()
                        } else {
                            header.into_any_element()
                        }
                    }))
                    // A top-level category keeps its 1px spacer without a title too (the input profile rows).
                    .when(*key == "voice_input_profile_category", |this| {
                        this.child(div().h(px(1.)))
                    })
                    // The Game Overlay widgets' fieldset: its legend is hidden, its description shows over the rows
                    // (`body-sm/normal`, `game-overlay-darker-cozy`: 18px at the list's top). The generated page does
                    // not carry it.
                    .when(*key == "overlay_widgets_list", |this| {
                        this.child(
                            div()
                                .text_size(px(14.))
                                .line_height(px(18.))
                                .font_weight(FontWeight(400.))
                                .text_color(color("--text-default"))
                                .child(dc_intl::tr("Choose what shows up in your overlay.")),
                        )
                    })
                    .children(legend.map(|legend| {
                        div()
                            .pt(px(8.))
                            .text_size(px(16.))
                            .line_height(px(20.))
                            .font_weight(FontWeight(600.))
                            .text_color(color("--text-strong"))
                            .child(legend)
                    }))
                    .child(
                        div()
                            .flex()
                            .when(*split, |this| this.flex_row().gap(px(16.)))
                            .when(!*split, |this| this.flex_col().gap(px(*gap)))
                            .when(legend.is_some(), |this| this.pt(px(16.)))
                            .children(group.map(|group| {
                                div()
                                    .mt(px(8.))
                                    .mb(px(4.))
                                    .text_size(px(16.))
                                    .line_height(px(20.))
                                    .font_weight(FontWeight(600.))
                                    .text_color(color("--text-muted"))
                                    .child(group)
                            }))
                            .children(rows),
                    )
                    .into_any_element()
            }
            Node::Divider => divider(),
            Node::Rule => div()
                .h(px(1.))
                .bg(color("--border-subtle"))
                .into_any_element(),
            Node::Switch { key, .. } if *key == voice::SENSITIVITY => {
                self.sensitivity_row(width, window, cx)
            }
            Node::Custom { key, .. } if *key == super::connections::ADD => self.connection_grid(cx),
            Node::Custom { key, .. } if *key == super::connections::ACCOUNTS => {
                self.connected_accounts(cx)
            }
            Node::Custom { key, .. } if *key == super::connections::APPS => {
                self.authorized_apps(cx)
            }
            Node::Custom { key, .. } if *key == super::content_filters::FILTERS => {
                self.content_filters(width, cx)
            }
            Node::Switch { key, .. } if *key == super::keybinds::CUSTOM => {
                self.kb_custom(width, cx)
            }
            Node::Custom { key, .. } if *key == super::keybinds::DEFAULT => self.kb_defaults(),
            Node::Switch { key, .. } if *key == super::privacy::ACTIVITY_GUILDS => {
                self.activity_guild_list(width, cx)
            }
            Node::Switch {
                key,
                label,
                badge,
                description,
                on,
            } => {
                // The sound rows show the notification store (`NotificationSettingsStore`), not a local copy.
                let on = crate::sounds::switch_value(key)
                    .or_else(|| {
                        crate::notifications::switch_value(
                            key,
                            self.stores.current_user.as_ref().map(|user| user.id),
                        )
                    })
                    .or_else(|| self.action_switch_value(key))
                    .unwrap_or_else(|| self.choice_on(key, *on));
                // The System page's startup switches: the registry's truth, and start minimized off without it.
                let (on, system_disabled) = match self.system_switch(key) {
                    Some((on, disabled)) => (on, disabled),
                    None => (on, false),
                };
                // `APPEARANCE_DISPLAY_COMPACT_AVATARS` (module 158935 `no`): the switch is locked, and shows on, while
                // messages are not compact; compact lets it choose.
                let (on, avatars_locked) = if *key == "appearance_display_compact_avatars" {
                    let compact = self.compact_messages();
                    (!compact || on, !compact)
                } else {
                    (on, false)
                };
                let disabled = system_disabled
                    || self.action_switch_disabled(key)
                    || avatars_locked
                    || self.voice_disabled(key)
                    || self.appearance_switch_disabled(key)
                    || (*key == crate::sounds::SELECTED_CHANNEL
                        && crate::sounds::switch_value(crate::sounds::DISABLE_ALL) == Some(true));
                // "Enable High Contrast Mode" carries a NEW badge until its dismissible content is dismissed
                // (`getDismissibleBadges`, module 158935).
                let badge = *badge || (*key == "high_contrast_mode" && self.high_contrast_badge());
                let row = self.switch_row(
                    key,
                    label,
                    badge,
                    self.messaging_description(key).unwrap_or(description),
                    on,
                    disabled,
                    width,
                    window,
                    cx,
                );
                div()
                    .min_h(px(48.))
                    .py(px(8.))
                    // Debug Logging's fieldset: the switch, then Upload Logs and Show Folder 4px under it.
                    .child(if *key == voice::extra::DEBUG_LOGGING {
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .child(row)
                            .child(self.debug_log_buttons(cx))
                            .into_any_element()
                    } else {
                        row.into_any_element()
                    })
                    // The row keeps its content at the top of its 48px (`baseSettingWrapper`), not centred in it.
                    .into_any_element()
            }
            Node::Slider {
                key,
                label,
                description,
                ..
            } if *key == voice::INPUT_VOLUME
                || *key == voice::OUTPUT_VOLUME
                || *key == voice::SOUNDBOARD_VOLUME
                || *key == voice::SOUNDMOJI_VOLUME
                || *key == voice::extra::ATTENUATION
                || *key == voice::extra::STREAM_ATTEN_STRENGTH =>
            {
                self.slider_row(key, label, description, width, cx)
            }
            Node::Slider {
                key,
                label,
                badge,
                description,
                marks,
                default_mark,
                ..
            } if super::controls::spec(key).is_some() => {
                let row = self.marked_slider_row(
                    key,
                    label,
                    *badge,
                    description,
                    marks,
                    *default_mark,
                    width,
                    cx,
                );
                if *key == super::controls::SPEECH_RATE {
                    div()
                        .flex()
                        .flex_col()
                        .child(row)
                        .child(self.tts_preview_button(cx))
                        .into_any_element()
                } else {
                    row
                }
            }
            Node::Slider {
                label,
                badge,
                description,
                marks,
                default_mark,
                value,
                ..
            } => div()
                .min_h(px(48.))
                .py(px(8.))
                .flex()
                .flex_col()
                .child(label_block(label, *badge, description).mb(px(8.)))
                .child(slider(marks, *default_mark, *value, width))
                .into_any_element(),
            Node::Radio {
                key,
                label,
                badge,
                description,
                options,
                selected,
            } => {
                let selected = self.choice_index(key, *selected);
                div()
                    .min_h(px(48.))
                    .py(px(8.))
                    .flex()
                    .flex_col()
                    .child(label_block(label, *badge, description).mb(px(8.)))
                    .child(
                        div()
                            .pt(px(8.))
                            .pb(px(4.))
                            .flex()
                            .flex_col()
                            .gap(px(16.))
                            .children(options.iter().enumerate().map(|(index, option)| {
                                self.radio_option(key, index, option, index == selected, cx)
                            })),
                    )
                    .into_any_element()
            }
            // The generated page holds only the select; the fieldset around it is drawn whole.
            Node::Select { key, .. } if *key == super::soundboard::ENTRANCE_SOUNDS => {
                self.entrance_sounds_row(cx)
            }
            Node::Select {
                key,
                label,
                badge,
                description,
                value,
                vertical,
                width: field,
            } if SELECT_OPTIONS.iter().any(|(select, ..)| select == key)
                || *key == super::privacy::GUILD_SELECTOR =>
            {
                let field = if *vertical {
                    (*field < width).then_some(*field)
                } else {
                    Some(*field)
                };
                let select = self.settings_select(key, value, field, cx);
                let description = if *key == "voice_noise_suppression_setting" {
                    NOISE_DESCRIPTION
                } else {
                    description
                };
                if *vertical {
                    div()
                        .min_h(px(48.))
                        .py(px(8.))
                        .flex()
                        .flex_col()
                        .when(!label.is_empty(), |this| {
                            this.child(label_block(label, *badge, description).mb(px(8.)))
                        })
                        .child(select)
                        .children(if *key == super::privacy::GUILD_SELECTOR {
                            self.guild_selector_note()
                        } else {
                            None
                        })
                        .into_any_element()
                } else {
                    div()
                        .min_h(px(48.))
                        .py(px(8.))
                        .flex()
                        .gap(px(COLUMN_GAP))
                        .child(
                            label_block(label, *badge, description)
                                .w(px(width - COLUMN_GAP - field.unwrap_or(0.))),
                        )
                        .child(select)
                        .into_any_element()
                }
            }
            Node::Select {
                label,
                badge,
                description,
                value,
                vertical,
                width: field,
                ..
            } => {
                if *vertical {
                    div()
                        .min_h(px(48.))
                        .py(px(8.))
                        .flex()
                        .flex_col()
                        .child(label_block(label, *badge, description).mb(px(8.)))
                        .child(select_field(value, (*field < width).then_some(*field)))
                        .into_any_element()
                } else {
                    div()
                        .min_h(px(48.))
                        .py(px(8.))
                        .flex()
                        .gap(px(COLUMN_GAP))
                        .child(
                            label_block(label, *badge, description)
                                .w(px(width - COLUMN_GAP - field)),
                        )
                        .child(select_field(value, Some(*field)))
                        .into_any_element()
                }
            }
            Node::Control {
                key,
                label,
                badge,
                description,
                icon,
                value,
                buttons,
                clickable,
            } => {
                let mut row = super::Row::new(label);
                if *badge {
                    row = row.badge();
                }
                if !description.is_empty() {
                    row = row.description(runs_text(description, "--text-subtle"));
                }
                if let Some(icon) = icon {
                    row = row.leading(super::tile(icon, "--background-mod-muted", "--icon-strong"));
                }
                if *clickable {
                    row = row.link((!value.is_empty()).then(|| (*value).to_owned()));
                    // A navigator opens the page of its `destinationKey`. The press is the row's own, so its whole
                    // hover box answers, the 12px it reaches past the panel's column included (a wrapper sized by
                    // the column left those edges dead).
                    let key: &'static str = key;
                    return div()
                        .child(
                            row.press(
                                SharedString::from(format!("navigator-{key}")),
                                cx.listener(move |this, _, _, cx| {
                                    this.settings_navigate(key, cx);
                                    cx.notify();
                                }),
                            )
                            .render(),
                        )
                        .into_any_element();
                } else if !buttons.is_empty() || !value.is_empty() {
                    row = row.trailing(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(16.))
                            .when(!value.is_empty(), |this| this.child(super::value(*value)))
                            .children(buttons.iter().enumerate().map(|(index, (text, kind))| {
                                let id = SharedString::from(format!("button-{key}-{index}"));
                                let reset = *key == voice::extra::RESET;
                                // Reset all Voice & Video settings asks first (`rA`).
                                let key: &'static str = key;
                                div()
                                    .id(SharedString::from(format!("{id}-click")))
                                    .when(reset, |this| {
                                        this.on_click(cx.listener(|this, _, _, cx| {
                                            this.voice.ask_reset();
                                            cx.notify();
                                        }))
                                    })
                                    .when(!reset, |this| {
                                        this.on_click(cx.listener(move |this, _, _, cx| {
                                            this.settings_button_clicked(key, index, cx);
                                            cx.notify();
                                        }))
                                    })
                                    .when(
                                        key == super::notifications_page::UNSUBSCRIBE
                                            && self.unsubscribe_disabled(),
                                        |this| this.opacity(0.5),
                                    )
                                    .child(button(id, text, *kind))
                            })),
                    );
                }
                row.render()
            }
            // The captured notice under the message-request switch has the same Confirm Age button as the filters'.
            Node::Notice { key, text } if *key == "message_requests_notice_setting" => {
                if self.stores.account.nsfw_allowed {
                    return div().into_any_element();
                }
                // Captured: 24px under the switch (the column gap is 16) and 9px more than the column gap above
                // the next divider.
                div()
                    .mt(px(8.))
                    .mb(px(9.))
                    .child(super::content_filters::age_notice(
                        "message-requests-confirm-age",
                        text,
                        cx.weak_entity(),
                    ))
                    .into_any_element()
            }
            Node::Notice { key, text } => info_notice(key, text, None, None).into_any_element(),
            Node::Accordion {
                key,
                label,
                description,
                children,
            } => {
                let open = self.setting_choices.get(key) == Some(&Choice::On(true));
                // The sounds list shows its first four sounds (Deafen to Unmute, with the rules between) before
                // the "Show 18 more sounds" row; the rest sit behind it.
                let (shown, children): (&'static [Node], &'static [Node]) =
                    if *key == VOICE_SOUNDS_LIST && children.len() > SOUNDS_SHOWN_NODES + 1 {
                        (
                            &children[..SOUNDS_SHOWN_NODES],
                            &children[SOUNDS_SHOWN_NODES + 1..],
                        )
                    } else {
                        (&[], children)
                    };
                // `ji1uNt` / `0JYT98`: "Show 18 more sounds", then "Hide 18 sounds".
                let label: &'static str = if open && *key == VOICE_SOUNDS_LIST {
                    "Hide 18 sounds"
                } else {
                    label
                };
                let header = div()
                    .id(SharedString::from(format!("accordion-{key}")))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .mx(px(-12.))
                    .p(px(12.))
                    .rounded(px(16.))
                    .cursor_pointer()
                    .hover(|style| style.bg(color("--interactive-background-hover")))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.setting_choices.insert(key, Choice::On(!open));
                        cx.notify();
                    }))
                    .child(if *key == voice::ADVANCED_ACCORDION {
                        // `useCollapsedSubtitle`: the titles of the rows it holds now.
                        label_block(label, false, &[]).flex_1().child(
                            div()
                                .text_size(px(14.))
                                .line_height(px(18.))
                                .text_color(color("--text-subtle"))
                                .child(self.voice_accordion_subtitle(children)),
                        )
                    } else {
                        label_block(label, false, description).flex_1()
                    })
                    .child(
                        div()
                            .flex_none()
                            .size(px(48.))
                            .rounded(px(8.))
                            .bg(color("--background-mod-subtle"))
                            .flex()
                            .items_center()
                            .justify_center()
                            // `iconClosed_MdUQoo` turns the up chevron over (`rotateX(180deg)`): closed points down.
                            // The file named `settings_accordion_open` holds the turned one.
                            .child(mask_icon(
                                if open {
                                    "settings_accordion_closed"
                                } else {
                                    "settings_accordion_open"
                                },
                                24.,
                                "--text-default",
                            )),
                    );
                let rows: Vec<AnyElement> = if open {
                    children
                        .iter()
                        .filter(|child| self.voice_row_shown(child.key()))
                        .map(|child| self.render_node(child, width, window, cx))
                        .collect()
                } else {
                    Vec::new()
                };
                let shown_rows: Vec<AnyElement> = shown
                    .iter()
                    .map(|child| self.render_node(child, width, window, cx))
                    .collect();
                let has_shown = !shown_rows.is_empty();
                div()
                    .flex()
                    .flex_col()
                    .when(has_shown, |this| {
                        this.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(8.))
                                .pb(px(8.))
                                .children(shown_rows),
                        )
                    })
                    // `hoverDivider_gdjnu7`: the sounds list's last rule sits on the accordion's own row.
                    .when(has_shown, |this| {
                        this.child(div().h(px(1.)).bg(color("--border-subtle")))
                    })
                    .child(header)
                    .child(
                        div()
                            .when(!open, |this| this.h(px(0.)))
                            .when(open, |this| this.pt(px(16.)).flex().flex_col().gap(px(16.)))
                            .children(rows),
                    )
                    .into_any_element()
            }
            Node::Custom { key, height } => match *key {
                "appearance_default_themes" => self.default_themes(cx),
                "appearance_custom_themes_upsell" => self.custom_theme_card(window, cx),
                "appearance_client_themes" => self.color_themes(cx),
                "appearance_in_app_icon" => self.app_icon_grid(cx),
                // The Accessibility preview's place: its box follows the window height (`max-height: 25vh`).
                "decoration"
                    if self
                        .settings
                        .as_ref()
                        .is_some_and(|open| open.page == super::Page::Accessibility) =>
                {
                    self.accessibility_spacer(window)
                }
                _ => self
                    .billing_custom(key, cx)
                    .or_else(|| self.voice_custom(key, width, window, cx))
                    .or_else(|| self.detect_custom(key, window, cx))
                    .unwrap_or_else(|| div().h(px(*height)).into_any_element()),
            },
        }
    }

    /// `s5.e`: Upload Logs and Show Folder, secondary buttons 8px apart. Upload Logs is spent after one try (`isDisabled`)
    /// and shows as busy while it runs (`loading`).
    fn debug_log_buttons(&self, cx: &mut Context<Self>) -> AnyElement {
        let (uploading, spent) = self.upload_state();
        let busy = uploading || spent;
        div()
            .flex()
            .gap(px(8.))
            .child(
                div()
                    .id("voice-upload-logs")
                    .when(busy, |this| this.opacity(0.5))
                    .when(!busy, |this| {
                        this.on_click(cx.listener(|this, _, _, cx| this.voice_upload_logs(cx)))
                    })
                    .child(button(
                        "voice-upload-logs-button",
                        dc_intl::tr("Upload Logs"),
                        ButtonKind::Secondary,
                    )),
            )
            .child(
                div()
                    .id("voice-show-folder")
                    .on_click(cx.listener(|this, _, _, cx| this.voice_show_folder(cx)))
                    .child(button(
                        "voice-show-folder-button",
                        dc_intl::tr("Show Folder"),
                        ButtonKind::Secondary,
                    )),
            )
            .into_any_element()
    }

    /// A 660px switch row with a plain description, for pages outside the settings layer (the Library's Settings).
    pub(in crate::ui) fn switch_row_for(
        &self,
        key: &'static str,
        label: &'static str,
        description: &'static str,
        on: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let runs: Runs = match key {
            "library_install_shortcut_desktop" => {
                &[("When installing games from the Discord Store.", false)]
            }
            _ => &[(
                "When installing games from the Discord Store. Also makes your games discoverable via windows search.",
                false,
            )],
        };
        debug_assert_eq!(runs[0].0, description);
        self.switch_row(key, label, false, runs, on, false, 660., window, cx)
    }

    /// A switch row (`container_VhFsFg`): the label and description in their grid track, the switch at the end.
    /// Disabled, the label and switch are at half opacity and the switch takes no clicks.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn switch_row(
        &self,
        key: &'static str,
        label: &'static str,
        badge: bool,
        description: Runs,
        on: bool,
        disabled: bool,
        width: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let extent = label_extent(window, label, badge, description);
        let label_width = label_track(width - COLUMN_GAP, extent, SWITCH_WIDTH);
        // "Preview Sound" plays the row's sound (`aZ`); the link is the whole description.
        let preview = crate::sounds::row_sound(key)
            .filter(|_| matches!(description, [("Preview Sound", true)]));
        let cap = description_max_width(window);
        let block = |description: Runs, cx: &mut Context<Self>| {
            if disabled {
                label_block_capped(label, badge, description, Some(cap))
            } else {
                label_block_toggling(label, badge, description, Some(cap), (key, on), cx)
            }
        };
        let label_side = match preview {
            Some(sound) => block(&[], cx).child(
                div()
                    .max_w(cap)
                    .text_size(px(14.))
                    .line_height(px(18.))
                    .text_color(color("--text-subtle"))
                    .child(
                        self.text_with_link(key, "", "Preview Sound", "", cx, move |_, _| {
                            crate::sounds::preview(sound)
                        }),
                    ),
            ),
            None => block(description, cx),
        };
        div()
            .flex()
            .when(description.is_empty(), |this| this.items_center())
            .justify_between()
            .gap(px(COLUMN_GAP))
            .child(
                label_side
                    .w(px(label_width))
                    .when(disabled, |this| this.opacity(0.5)),
            )
            .child(switch(
                SharedString::from(format!("switch-{key}")),
                on,
                disabled,
                cx,
                key,
            ))
    }

    fn radio_option(
        &self,
        key: &'static str,
        index: usize,
        option: &'static RadioOption,
        selected: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .id(SharedString::from(format!("radio-{key}-{index}")))
            .flex()
            .gap(px(12.))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| {
                this.setting_choices.insert(key, Choice::Index(index));
                this.voice_setting_changed(key);
                cx.notify();
            }))
            .child(radio_dot(selected))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .min_w(px(0.))
                    .child(
                        div()
                            .text_size(px(16.))
                            .line_height(px(20.))
                            .text_color(color("--text-default"))
                            .child(dc_intl::tr(option.label)),
                    )
                    .when(!option.description.is_empty(), |this| {
                        this.child(
                            div()
                                .mt(px(4.))
                                .child(runs_text(option.description, "--text-subtle")),
                        )
                    }),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod voice_tests {
    use super::*;

    /// The select's rows in module 158935's order become the processors' choices: `KRISP`, `STANDARD`, `NONE`.
    #[test]
    fn noise_suppression_rows_map_to_the_processors() {
        let (_, _, options) = SELECT_OPTIONS
            .iter()
            .find(|(key, ..)| *key == "voice_noise_suppression_setting")
            .expect("the select opens");
        assert_eq!(*options, ["DeepFilterNet", "Standard", "None"]);
        assert_eq!(suppression(0), dc_voice::Suppression::DeepFilterNet);
        assert_eq!(suppression(1), dc_voice::Suppression::Standard);
        assert_eq!(suppression(2), dc_voice::Suppression::None);
    }

    /// cloudcord's switch sits right after Echo Cancellation, off unless turned on.
    #[test]
    fn room_echo_follows_echo_cancellation() {
        assert_eq!(ROOM_ECHO_AFTER, "voice_echo_cancellation_setting");
        assert!(matches!(
            ROOM_ECHO,
            Node::Switch {
                key: ROOM_ECHO_KEY,
                on: false,
                ..
            }
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::label_track;
    use gpui::px;

    #[test]
    fn short_labels_split_the_spare_width_evenly() {
        // "Make links stand out more." on the Accessibility page: label 392, switch track 280.
        let width = label_track(672., (px(160.), px(60.)), 48.);
        assert_eq!(width, 392.);
    }

    #[test]
    fn long_labels_take_what_they_need_and_share_the_rest() {
        // A description 572 wide leaves 52, half of it to each track: 598 and 74, as captured.
        assert_eq!(label_track(672., (px(572.), px(80.)), 48.), 598.);
        // Wider than the room: the label stops where the switch begins.
        assert_eq!(label_track(672., (px(900.), px(80.)), 48.), 624.);
    }
}
