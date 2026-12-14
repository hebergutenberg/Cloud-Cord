//! The Accessibility page's sticky "Preview" decoration (module 158935 `te.decoration`, `sticky: !0`; classes of
//! 345016 and the panel's `decorationWrapper_nNq2Vb.sticky_nNq2Vb` of 525473): two example messages written by the
//! current user (`createMessage` of 963852 defaults the author to `getCurrentUser()`), the reactions, three member
//! avatars and an "Example Button", drawn with the chat font size, message display, group spacing, link underline,
//! reactions, role colour and display name style settings the page sets.
//!
//! The wrapper is `position: sticky; top: 64px` with 48px under it; its `:before` paints `--background-base-low`
//! 64px past every side of it, opaque down to the wrapper's bottom and fading out 52px below (`mask-image`
//! `#000 calc(100% - 64px)`, `transparent calc(100% - 12px)`), and lets the pointer through.

use super::{Root, color, panel_nudge};
use crate::ui::{avatar_source, desaturated, format_timestamp, name_styles, saturation, scrollbar};
use dc_intl::Arg;
use dc_state::User;
use gpui::{
    AnyElement, FontWeight, IntoElement, ParentElement, Rgba, ScrollHandle, Styled, Window, div,
    img, prelude::*, px,
};
use std::borrow::Cow;

/// `top: var(--space-64)`: where the wrapper sticks, and the panel's own top margin.
pub(super) const TOP: f32 = 64.;
/// The "Preview" title: 20px of `body-md/medium` and `margin-bottom: var(--space-8)` (`previewTitle_TpS9Es`).
const LABEL: f32 = 28.;
/// `margin-bottom: var(--space-48)` of the sticky wrapper.
const GAP_BELOW: f32 = 48.;
/// The `:before` reaches 64px past the wrapper (`inset: calc(var(--space-64) * -1)`).
const COVER_OUTSET: f32 = 64.;
/// The mask goes from opaque at the wrapper's bottom to transparent 52px below it (`100% - 64px` to `100% - 12px`).
const FADE: f32 = 52.;
/// `padding: var(--space-24)` and the 1px `--border-normal` of `preview_TpS9Es`.
const PADDING: f32 = 24.;
const BORDER: f32 = 1.;
/// The thin scrollbar's stable gutter (`scrollbarGutterStable_tqapBM thin_tqapBM`): the grid ends 8px earlier.
const GUTTER: f32 = 8.;
/// `previewRight_TpS9Es`: three 32px avatars 6px apart, 20px, then the 32px button (160px in the capture).
const RIGHT_COLUMN: f32 = 32. * 3. + 6. * 2. + 20. + 32.;
/// A cozy message: 2px padding above and below, the 22px header and the content line (`cozyMessage_SY_P2T`).
const COZY_FRAME: f32 = 2. + 22. + 2.;
/// The reactions under a message's text: 4px, the 30px pills and the rest of the accessory block (86px message
/// with them, 48px without, in accessibility-darker-cozy).
const REACTIONS: f32 = 38.;
/// Where the cozy text column ends, from the inside of the right border: the 120px button column and the grid's 8px
/// gap after the gutter and padding, the message list's 16px shift and the message's 24px end padding (text right
/// edge 913.5 against the border at 1113.5 in accessibility-darker-cozy).
const TEXT_END: f32 = PADDING + GUTTER + 120. + 8. + 16. + 24.;
/// The author's name colour the preview passes (`colorString: "#dd80f4"`).
pub(super) const AUTHOR_COLOR: u32 = 0xdd80f4;
/// The link of the second message (`4rDfgM` with `link`).
const LINK: &str = "https://discord.com/accessibility";

/// The default avatars of the three members (`F`: discriminators 2, 3 and 4).
pub(super) fn requests() -> [(String, String); 3] {
    [2u8, 3, 4].map(|index| {
        (
            format!("avatar:default:{index}"),
            format!("https://cdn.discordapp.com/embed/avatars/{index}.png"),
        )
    })
}

/// The sizes the page needs from the preview.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Layout {
    /// The bordered box: its content, capped at `max-height: 25vh`.
    pub box_height: f32,
    /// What scrolls inside the border: the padding and the taller of the messages and the right column.
    pub content_height: f32,
}

impl Layout {
    /// The space the wrapper keeps in the page: title, box and the 48px under it.
    pub(super) fn spacer(&self) -> f32 {
        LABEL + self.box_height + GAP_BELOW
    }

    /// The bottom of the stuck wrapper below the top of the scroller.
    pub(super) fn bottom(&self) -> f32 {
        TOP + LABEL + self.box_height
    }
}

/// The height of the message list (`messages_TpS9Es`, `gap` the group spacing).
fn messages_height(compact: bool, line: f32, spacing: f32, reactions: bool) -> f32 {
    let accessory = if reactions { REACTIONS } else { 0. };
    if compact {
        2. * (line + 2.) + spacing + accessory
    } else {
        (COZY_FRAME + line + accessory) + spacing + (COZY_FRAME + line)
    }
}

pub(super) fn layout(
    viewport_height: f32,
    compact: bool,
    line: f32,
    spacing: f32,
    reactions: bool,
) -> Layout {
    let content_height =
        2. * PADDING + messages_height(compact, line, spacing, reactions).max(RIGHT_COLUMN);
    Layout {
        box_height: (content_height + 2. * BORDER).min(viewport_height * 0.25),
        content_height,
    }
}

/// How the author's name shows the preview's colour under "Role Colors" (`roleStyle`, module 315934): coloured
/// "In names", a role dot before a default-coloured name "Next to names", neither when hidden.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum NameLook {
    Colored,
    Dot,
    Plain,
}

pub(super) fn name_look(colored: bool, dot: bool) -> NameLook {
    if colored {
        NameLook::Colored
    } else if dot {
        NameLook::Dot
    } else {
        NameLook::Plain
    }
}

/// The author shown on both messages: the current user's global name, else the username (`getName` of the
/// author; the preview channel is not in the store, so no server nickname applies).
pub(super) fn author_name(user: &User) -> &str {
    user.display_name()
}

/// The second message split around its link: `formatToPlainString` fills `{link}`, then the message's markdown
/// turns the URL into a link wherever the locale put it.
pub(super) fn link_message(text: &str) -> (String, String) {
    match text.find(LINK) {
        Some(at) => (text[..at].to_owned(), text[at + LINK.len()..].to_owned()),
        None => (text.to_owned(), String::new()),
    }
}

impl Root {
    fn preview_layout(&self, window: &Window) -> Layout {
        let line = (self.chat_font_size() * 1.375).round();
        layout(
            window.viewport_size().height.into(),
            self.compact_messages(),
            line,
            self.message_group_spacing(),
            self.preview_reactions(),
        )
    }

    /// `renderReactions` (`U.jW`): the first message carries its reactions only while it is on.
    fn preview_reactions(&self) -> bool {
        self.pref_on("chat_emoji_render_reactions", true)
    }

    /// The decoration's place in the page (the `decoration` node).
    pub(super) fn accessibility_spacer(&self, window: &Window) -> AnyElement {
        div()
            .h(px(self.preview_layout(window).spacer()))
            .into_any_element()
    }

    /// Where a category clicked in the subnav lands: `scrollPanelNodeIntoView` (module 397274) pads the target by 16px
    /// plus the stuck decoration's bottom, and the category's marker is 60px below its top.
    pub(super) fn accessibility_scroll_margin(&self, window: &Window) -> f32 {
        16. + 60. + self.preview_layout(window).bottom()
    }

    /// The stuck wrapper over the scroller, under its scrollbar: the cover, the title and the box.
    pub(super) fn accessibility_preview(&self, window: &mut Window) -> AnyElement {
        let layout = self.preview_layout(window);
        let page = color("--background-base-low");
        let mut clear = page;
        clear.a = 0.;
        let width: f32 = window.viewport_size().width.into();
        let solid = layout.bottom();
        let (scroll, stamp) = self
            .settings
            .as_ref()
            .map(|open| {
                (
                    open.preview_scroll.clone(),
                    open.preview_stamp(self.preview_reactions()),
                )
            })
            .unwrap_or_else(|| (ScrollHandle::new(), chrono::Utc::now().timestamp()));
        div()
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .h(px(solid + FADE))
            .overflow_hidden()
            .flex()
            .justify_center()
            .child(
                div()
                    .relative()
                    .w_full()
                    .max_w(px(728.))
                    .ml(px(panel_nudge(width)))
                    .px(px(16.))
                    .h(px(solid + FADE))
                    .child(
                        div()
                            .relative()
                            .size_full()
                            .child(
                                div()
                                    .absolute()
                                    .top_0()
                                    .left(px(-COVER_OUTSET))
                                    .right(px(-COVER_OUTSET))
                                    .h(px(solid))
                                    .bg(page),
                            )
                            .child(
                                div()
                                    .absolute()
                                    .top(px(solid))
                                    .left(px(-COVER_OUTSET))
                                    .right(px(-COVER_OUTSET))
                                    .h(px(FADE))
                                    .bg(gpui::linear_gradient(
                                        180.,
                                        gpui::linear_color_stop(page, 0.),
                                        gpui::linear_color_stop(clear, 1.),
                                    )),
                            )
                            .child(
                                div()
                                    .absolute()
                                    .top(px(TOP))
                                    .left_0()
                                    .right_0()
                                    .text_size(px(16.))
                                    .line_height(px(20.))
                                    .font_weight(FontWeight(500.))
                                    .text_color(color("--text-muted"))
                                    .child(dc_intl::t("RC22qg")),
                            )
                            .child(
                                div()
                                    .absolute()
                                    .top(px(TOP + LABEL))
                                    .left_0()
                                    .right_0()
                                    .h(px(layout.box_height))
                                    .rounded(px(8.))
                                    .border_1()
                                    .border_color(color("--border-normal"))
                                    .bg(page)
                                    .overflow_hidden()
                                    .child(self.preview_scroll(layout, scroll.clone(), stamp))
                                    .child(
                                        div()
                                            .absolute()
                                            .top_0()
                                            .right_0()
                                            .bottom_0()
                                            .w(px(GUTTER))
                                            .child(scrollbar::vertical(
                                                scroll,
                                                scrollbar::THIN,
                                                false,
                                                None,
                                            )),
                                    ),
                            ),
                    ),
            )
            .into_any_element()
    }

    fn preview_member(&self, index: u8, status: &'static str) -> gpui::Div {
        let image = self.images.get(&format!("avatar:default:{index}")).cloned();
        let ring = "--background-base-low";
        div()
            .relative()
            .size(px(32.))
            .flex_none()
            .children(image.map(|image| img(image).size(px(32.)).rounded_full()))
            .child(if status == "mobile" {
                mobile_status_32(ring).into_any_element()
            } else {
                crate::ui::status_dot_sized(status, ring, 10., 3.).into_any_element()
            })
    }

    /// The author's name: the user's name in their display name style's font (a server channel shows no effect),
    /// with the preview's colour as "Role Colors" shows it.
    fn preview_name(&self, user: &User) -> gpui::Div {
        let look = name_look(self.role_names_colored(), self.role_dots_shown());
        let accent = {
            let colour = gpui::rgb(AUTHOR_COLOR);
            if self.pref_on("desaturate_custom_colors", false) && saturation() < 1. {
                desaturated(colour, saturation())
            } else {
                colour
            }
        };
        let name: Rgba = if look == NameLook::Colored {
            accent
        } else {
            color("--text-strong")
        };
        let styles = self.name_styles(user, None);
        div()
            .flex()
            .flex_none()
            .items_center()
            .when(look == NameLook::Dot, |this| {
                this.child(
                    div()
                        .flex_none()
                        .size(px(20.))
                        .mr(px(4.))
                        .rounded(px(4.))
                        .bg(color("--background-mod-normal"))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(crate::ui::role_dot::dot(AUTHOR_COLOR)),
                )
            })
            .child(
                div()
                    .text_size(px(16.))
                    .line_height(px(22.))
                    .font_weight(FontWeight(500.))
                    .text_color(name)
                    .child(name_styles::name(
                        "accessibility-preview-author",
                        author_name(user).to_owned(),
                        styles.as_ref(),
                        name_styles::Display::Font,
                    )),
            )
    }

    /// The messages and the right-hand column, positioned inside the border as in accessibility-darker-cozy.
    fn preview_scroll(
        &self,
        layout: Layout,
        scroll: ScrollHandle,
        stamp: i64,
    ) -> gpui::Stateful<gpui::Div> {
        let user = self.stores.current_user.clone().unwrap_or_default();
        let avatar = self.images.get(&avatar_source(&user).0).cloned();
        let size = self.chat_font_size();
        let line = (size * 1.375).round();
        let compact = self.compact_messages();
        let spacing = self.message_group_spacing();
        let underline = self.underline_links();
        let reactions = self.preview_reactions();
        let time = format_timestamp(stamp, 't');
        let first = dc_intl::t("BknJRT").to_owned();
        let (before, after) = link_message(&dc_intl::format(
            "4rDfgM",
            &[("link", Arg::Str(Cow::Borrowed(LINK)))],
        ));
        let stamp_text = |this: gpui::Div| {
            this.text_size(px(12.))
                .line_height(px(22.))
                .font_weight(FontWeight(500.))
                .text_color(color("--chat-text-muted"))
        };
        let body = |this: gpui::Div| {
            this.text_size(px(size))
                .line_height(px(line))
                .text_color(color("--text-default"))
        };
        let pill = |glyph: &'static str, count: &'static str, me: bool| {
            let image = self.images.get(&format!("emoji:{glyph}")).cloned();
            div()
                .h(px(30.))
                .px(px(6.))
                .rounded(px(8.))
                .flex()
                .flex_none()
                .items_center()
                .border_1()
                .when(me, |this| {
                    this.bg(color("--reaction-background-reacted-default"))
                        .border_color(color("--reaction-border-reacted-default"))
                })
                .when(!me, |this| {
                    this.bg(color("--reaction-background-default"))
                        .border_color(gpui::transparent_black())
                })
                .child(
                    div()
                        .size(px(20.))
                        .children(image.map(|image| img(image).size(px(20.)))),
                )
                .child(
                    div()
                        .ml(px(6.))
                        .min_w(px(12.))
                        .flex()
                        .justify_center()
                        .text_size(px(16.))
                        .line_height(px(16.))
                        .font_weight(FontWeight(600.))
                        .text_color(if me {
                            color("--reaction-text-reacted-default")
                        } else {
                            color("--text-subtle")
                        })
                        .child(count),
                )
        };
        // The wilted rose (`me: true`, 3) and the mouse trap (1).
        let pills = || {
            div()
                .mt(px(4.))
                .flex()
                .gap(px(6.))
                .child(pill("\u{1f940}", "3", true))
                .child(pill("\u{1faa4}", "1", false))
        };
        let link_line = || {
            let link = body(div()).text_color(color("--text-link")).child(LINK);
            div()
                .flex()
                .flex_wrap()
                .child(body(div()).child(before.clone()))
                .child(if underline { link.underline() } else { link })
                .when(!after.is_empty(), |this| {
                    this.child(body(div()).child(after.clone()))
                })
        };
        let first_top = PADDING + 2.;
        let content = if compact {
            // Compact lines: the time, the name and the text on one line, no avatars.
            let step = line + 2. + spacing;
            let second_top = first_top + step + if reactions { REACTIONS } else { 0. };
            let row = || {
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .child(stamp_text(div()).child(time.clone()))
                    .child(self.preview_name(&user))
            };
            div()
                .absolute()
                .top_0()
                .left_0()
                .w_full()
                .h(px(layout.content_height))
                .child(
                    div()
                        .absolute()
                        .left(px(PADDING))
                        .top(px(first_top))
                        .flex()
                        .flex_col()
                        .child(row().child(body(div()).child(first.clone())))
                        .when(reactions, |this| this.child(pills())),
                )
                .child(
                    row()
                        .absolute()
                        .left(px(PADDING))
                        .top(px(second_top))
                        .child(link_line()),
                )
        } else {
            let second =
                first_top + COZY_FRAME + line + spacing + if reactions { REACTIONS } else { 0. };
            // The name's and `headerText`'s 4px end margins: 8px to the time.
            let header = || {
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(self.preview_name(&user))
                    .child(stamp_text(div()).child(time.clone()))
            };
            let author_avatar = || {
                div()
                    .absolute()
                    .left(px(PADDING))
                    .size(px(40.))
                    .rounded_full()
                    .overflow_hidden()
                    .children(
                        avatar
                            .clone()
                            .map(|image| img(image).size(px(40.)).rounded_full()),
                    )
            };
            div()
                .absolute()
                .top_0()
                .left_0()
                .w_full()
                .h(px(layout.content_height))
                .child(author_avatar().top(px(first_top + 2.)))
                .child(
                    div()
                        .absolute()
                        .left(px(PADDING + 56.))
                        .right(px(TEXT_END))
                        .top(px(first_top))
                        .flex()
                        .flex_col()
                        .child(header())
                        .child(body(div()).child(first.clone()))
                        .when(reactions, |this| this.child(pills())),
                )
                .child(author_avatar().top(px(second + 2.)))
                .child(
                    div()
                        .absolute()
                        .left(px(PADDING + 56.))
                        .right(px(TEXT_END))
                        .top(px(second))
                        .flex()
                        .flex_col()
                        .child(header())
                        .child(link_line()),
                )
        };
        // `previewRight_TpS9Es`: the avatars over the button, against the end of the grid.
        let right = div()
            .absolute()
            .top(px(PADDING))
            .right(px(PADDING + GUTTER))
            .flex()
            .flex_col()
            .items_end()
            .gap(px(20.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_end()
                    .gap(px(6.))
                    .child(self.preview_member(2, "idle"))
                    .child(self.preview_member(3, "dnd"))
                    .child(self.preview_member(4, "mobile")),
            )
            // `Button` `sm` `primary` (384209 css): 1px border, 3px 11px padding, 60px at least.
            .child(
                div()
                    .h(px(32.))
                    .min_w(px(60.))
                    .px(px(12.))
                    .rounded(px(8.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(color("--control-primary-background-default"))
                    .text_size(px(14.))
                    .line_height(px(18.))
                    .font_weight(FontWeight(500.))
                    .text_color(color("--control-primary-text-default"))
                    .child(dc_intl::t("2RHHgz")),
            );
        div()
            .id("accessibility-preview")
            .size_full()
            .relative()
            .overflow_y_scroll()
            .track_scroll(&scroll)
            .child(
                div()
                    .relative()
                    .w_full()
                    .h(px(layout.content_height))
                    .child(content)
                    .child(right),
            )
    }
}

/// The phone of a member online on mobile at 32px (`svg-mask-status-online-mobile`, 573435 geometry for `SIZE_32`):
/// a 10x15 phone in a 16x21 hole reaching 3px past the corner, its screen and button cut out.
fn mobile_status_32(ring: &str) -> gpui::Div {
    div()
        .absolute()
        .right(px(-3.))
        .bottom(px(-3.))
        .w(px(16.))
        .h(px(21.))
        .rounded(px(4.2))
        .bg(color(ring))
        .child(
            div()
                .absolute()
                .left(px(3.))
                .top(px(3.))
                .w(px(10.))
                .h(px(15.))
                .rounded(px(1.875))
                .bg(color("--icon-status-online"))
                .child(
                    div()
                        .absolute()
                        .left(px(1.25))
                        .top(px(2.5))
                        .size(px(7.5))
                        .bg(color(ring)),
                )
                .child(
                    div()
                        .absolute()
                        .left(px(3.75))
                        .top(px(11.25))
                        .size(px(2.5))
                        .rounded_full()
                        .bg(color(ring)),
                ),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_author_is_the_current_user() {
        let mut user = User {
            username: "someone".into(),
            ..User::default()
        };
        assert_eq!(author_name(&user), "someone");
        user.global_name = Some("Some One".into());
        assert_eq!(author_name(&user), "Some One");
    }

    #[test]
    fn the_box_is_capped_at_a_quarter_of_the_window() {
        // accessibility-darker-cozy at 720px: 208px of content in a 180px box, a 208px wrapper.
        let at_720 = layout(720., false, 22., 16., true);
        assert_eq!(at_720.content_height, 208.);
        assert_eq!(at_720.box_height, 180.);
        assert_eq!(at_720.spacer(), 256.);
        assert_eq!(at_720.bottom(), 272.);
        // A tall window shows the whole content.
        assert_eq!(layout(1200., false, 22., 16., true).box_height, 210.);
    }

    #[test]
    fn messages_grow_past_the_right_column() {
        // 24px chat text (33px lines) and 24px of group spacing: 59 + 38 + 24 + 59 = 180.
        assert_eq!(layout(2000., false, 33., 24., true).content_height, 228.);
        // Without reactions the right column sets the height.
        assert_eq!(layout(2000., false, 22., 16., false).content_height, 208.);
    }

    #[test]
    fn role_colors_decide_the_name_look() {
        assert_eq!(name_look(true, false), NameLook::Colored);
        assert_eq!(name_look(false, true), NameLook::Dot);
        assert_eq!(name_look(false, false), NameLook::Plain);
    }

    #[test]
    fn the_link_is_found_wherever_the_locale_puts_it() {
        assert_eq!(
            link_message("here's a link https://discord.com/accessibility"),
            ("here's a link ".to_owned(), String::new())
        );
        assert_eq!(
            link_message("https://discord.com/accessibility ist ein Link"),
            (String::new(), " ist ein Link".to_owned())
        );
    }
}
