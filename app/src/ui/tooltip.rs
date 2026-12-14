//! Tooltips. Box from `tooltip_ZDdyhE`, caret from module 160733, trigger from 402883, spring from 280336, guild body from 396655.

use super::motion::{Drive, Presence, presets};
use super::{Root, SANS, badge_paths as paths, color, icon, kerning};
use dc_state::{Badge, Guild, Id};
use gpui::{
    AnyElement, App, Bounds, Context, Display, Element, ElementId, FontWeight, GlobalElementId,
    Image, ImageFormat, InspectorElementId, IntoElement, LayoutId, Pixels, Position, Radians, Rgba,
    SharedString, Stateful, Style, Transformation, Window, WindowId, canvas, deferred, div, img,
    point, prelude::*, px, svg,
};
use std::cell::RefCell;
use std::f32::consts::{FRAC_PI_2, PI};
use std::sync::Arc;

/// `spacing` default in module 160733.
pub(super) const SPACING: f32 = 11.;
/// `viewportPadding` default in module 508382.
const VIEWPORT_PADDING: f32 = 8.;
const MAX_WIDTH: f32 = 200.;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Side {
    Top,
    Bottom,
    /// In the official set; nothing built so far opens to the left.
    #[allow(dead_code)]
    Left,
    Right,
}

impl Side {
    fn opposite(self) -> Self {
        match self {
            Side::Top => Side::Bottom,
            Side::Bottom => Side::Top,
            Side::Left => Side::Right,
            Side::Right => Side::Left,
        }
    }
}

#[derive(Clone)]
pub(super) enum Body {
    Text(SharedString),
    /// Plain muted text (`body-sm/normal`, `text-muted`): the voters of a poll answer (module 119591 `L`).
    Muted(SharedString),
    /// The rail's text, in the guild tooltip's `body-md/semibold`.
    Heading(SharedString),
    Guild(Id),
    /// `richTooltipContent`: a medium title over muted text, both `body-sm`.
    Rich(SharedString, SharedString),
    /// A direct message on the server rail (module 396655 `tN`): its name, then who is in its call, streaming or in
    /// an Activity, and whether it is muted.
    DirectMessage(Id),
    /// Not in the pinned client: UserVoiceShow's `VoiceChannelTooltip` (`plugin_hooks/user_voice_show.rs`): "In Voice
    /// Chat", the channel, then the speaker (locked or not) and the avatars of who is in it (`UserSummaryItem`, 18px,
    /// at most 13).
    VoiceChannel {
        channel: SharedString,
        locked: bool,
        members: Vec<Id>,
    },
    /// Module 683063 `u` with a server's 24px icon as its asset and no body (`richTooltipContent_xlDuA-`: 8px by
    /// 12px inside, the icon 8px before a `body-sm/medium` title, up to 272px wide): the voice invite card's channel.
    GuildTitle {
        guild: Id,
        title: SharedString,
    },
    /// A quick reaction of the message hover bar (`np` in module 891522): `:name:` in `body-sm/medium` `text-strong`
    /// over the hint in `body-xs/normal` `text-default`, both centred (`emojiTooltipText_V_VY9Q`).
    Emoji(SharedString, SharedString),
    /// A profile badge (`ed.A` in module 328464): the art over the eyebrow, the title in the display face and a line
    /// of text, centred in a 200px card. `image` is the key of the art in `Root::images`.
    Badge {
        image: Option<String>,
        eyebrow: Option<SharedString>,
        title: SharedString,
        body: Option<SharedString>,
    },
    /// `tooltipWithShortcut_ZDdyhE` (module 866665, `909091.*.css`): `body-sm/medium` text centred 4px over a shortcut
    /// combo (`475358`).
    Shortcut(SharedString, &'static str),
    /// A sticker's name behind `StickerSmallIcon` (module 679636 `rH`): the icon is 16px with a 2px margin, 4px
    /// from the text (`stickerIcon_y33UtT`, `stickerName_y33UtT`).
    Sticker(SharedString),
    /// The popout over a reaction pill (module 30492 `eT`): the emoji, then who reacted, from the reactors fetched
    /// under `fetch_key`. It has no caret and nothing to show until a name is known. Pressing the emoji and the
    /// sentence opens the Reactions modal on this reaction (`T`: module 191226 `$`).
    Reaction {
        emoji: String,
        fetch_key: String,
        label: String,
        count: usize,
        /// A super reaction's pill: its sentences, and the line under them.
        burst: Option<super::reaction_tip::BurstPrompt>,
        channel: Id,
        message: Id,
        /// The reaction as its route names it (`name:id`, or the character).
        route: String,
        /// The message's reactions when the popout opened, for the modal if the message is let go meanwhile.
        reactions: std::sync::Arc<Vec<dc_state::Reaction>>,
    },
    /// Green confirmation tooltip (`tooltipGreen_3_v8qp`, modules 664343 & 206845): `--green-360` background and white text.
    Green(SharedString),
    /// The popout over a stream's viewer pile (`P` of module 525788, `stream_viewers.rs`): who watches, as users in
    /// `channel`. It has no caret; `interactive` rows open the viewer's profile.
    StreamViewers {
        channel: Id,
        viewers: Vec<Id>,
        interactive: bool,
    },
}

/// The line under a super reaction's popout (`burstReactionTooltipPrompt` and `burstReactionTooltipSpacer` of
/// module 912842: 12px above, a `--border-subtle` rule and 8px; the Nitro mark is 24px with 5px after it, and the
/// text keeps `reactionTooltipText`'s 12px start). The upsell's "Unlock with Nitro" button is not drawn.
fn burst_prompt(
    prompt: super::reaction_tip::BurstPrompt,
    add: impl Fn(&mut App) + 'static,
) -> AnyElement {
    use super::reaction_tip::BurstPrompt;
    let (mark, text, indented) = match prompt {
        BurstPrompt::Sent { premium } => (premium, dc_intl::t!("ZbNJXn"), true),
        BurstPrompt::Add => (true, dc_intl::t!("kVfuVu"), true),
        BurstPrompt::Upsell => (false, dc_intl::t!("W1bMkq"), false),
    };
    div()
        .w_full()
        .mt(px(12.))
        .pt(px(8.))
        .border_t_1()
        .border_color(color("--border-subtle"))
        .flex()
        .items_center()
        .text_size(px(14.))
        .line_height(px(18.))
        .font_weight(FontWeight(400.))
        .when(mark, |row| {
            row.child(div().mr(px(5.)).flex_none().child(icon(
                "nitro_wheel",
                24.,
                "--text-default",
            )))
        })
        .child(
            div()
                .id("burst-reaction-tooltip-prompt")
                .flex_1()
                .min_w(px(0.))
                .when(indented, |text| text.ml(px(12.)))
                // `burstReactionTooltipPromptClickable`: "Add Super Reaction" adds one (`onReactionClick`).
                .when(prompt == BurstPrompt::Add, |text| {
                    text.cursor_pointer().on_click(move |_, _, cx| add(cx))
                })
                .child(text),
        )
        .into_any_element()
}

#[derive(Clone)]
pub(super) struct Tip {
    pub body: Body,
    pub side: Side,
    pub spacing: f32,
    /// How long the pointer rests on the target before the tooltip opens, in milliseconds (`delay` in module 280336).
    pub delay: u64,
    /// Optional shake offset in px (`Shaker`, module 568602, used by module 206845 at tiers 10-11).
    pub shake: (f32, f32),
    /// A tooltip the pointer can reach: leaving the target or the box closes it after `close` unless the pointer
    /// enters the other first.
    pub hold: Option<super::hover_popout::Timing>,
}

impl Tip {
    pub fn text(text: &'static str, side: Side) -> Self {
        Self {
            body: Body::Text(text.into()),
            side,
            spacing: SPACING,
            delay: 0,
            shake: (0., 0.),
            hold: None,
        }
    }

    pub fn body(body: Body, side: Side) -> Self {
        Self {
            body,
            side,
            spacing: SPACING,
            delay: 0,
            shake: (0., 0.),
            hold: None,
        }
    }

    pub fn shortcut(text: impl Into<SharedString>, bind: &'static str, side: Side) -> Self {
        Self::body(Body::Shortcut(text.into(), bind), side)
    }

    /// The same tip, opening after the pointer has rested for `milliseconds`.
    pub fn after(mut self, milliseconds: u64) -> Self {
        self.delay = milliseconds;
        self
    }

    /// The same tip, opening after `timing.open` and held open by its target and its box until the pointer has been
    /// away from both for `timing.close`.
    pub fn held(mut self, timing: super::hover_popout::Timing) -> Self {
        self.delay = timing.open;
        self.hold = Some(timing);
        self
    }

    /// The same tip, `spacing` pixels from its target.
    pub fn spaced(mut self, spacing: f32) -> Self {
        self.spacing = spacing;
        self
    }

    /// The same tip, offset by `shake` pixels (`568602.b`).
    pub fn shaken(mut self, shake: (f32, f32)) -> Self {
        self.shake = shake;
        self
    }

    /// The server rail keeps its tooltips 12px from the icon.
    pub fn rail(body: Body) -> Self {
        Self {
            body,
            side: Side::Right,
            spacing: 12.,
            delay: 0,
            shake: (0., 0.),
            hold: None,
        }
    }
}

#[derive(Clone)]
pub(super) struct Active {
    key: SharedString,
    tip: Tip,
    anchor: Bounds<Pixels>,
    /// The window whose element it belongs to (`anchor` is in that window's coordinates); `None` is the main window.
    window: Option<WindowId>,
}

impl Active {
    /// A tooltip placed by its owner rather than by hover, like a slider's value bubble, in the main window.
    pub fn new(key: SharedString, tip: Tip, anchor: Bounds<Pixels>) -> Self {
        Self {
            key,
            tip,
            anchor,
            window: None,
        }
    }

    /// The same tooltip, in the window `window` (the one its element was drawn in).
    pub fn in_window(mut self, window: WindowId) -> Self {
        self.window = Some(window);
        self
    }

    pub fn key(&self) -> &str {
        &self.key
    }

    pub fn anchor(&self) -> Bounds<Pixels> {
        self.anchor
    }
}

/// Whether a window's tooltip layer draws a tooltip that belongs to the window `tip`. `layer` is the window drawing
/// (`None` for the main window) and `popout` the popped-out call window, if open: that window draws only its own
/// tooltips, and the main window every other one, so a tooltip shows in the window that was hovered and nowhere else.
/// (A tooltip of the popped-out window is dropped when the window closes.)
pub(super) fn drawn_in(
    tip: Option<WindowId>,
    layer: Option<WindowId>,
    popout: Option<WindowId>,
) -> bool {
    let popped = popout.is_some() && tip == popout;
    if layer.is_some() && layer == popout {
        popped
    } else {
        !popped
    }
}

/// Where the box goes around its target, pushed along the target's edge to stay in the viewport.
fn place(
    anchor: Bounds<Pixels>,
    body: gpui::Size<Pixels>,
    side: Side,
    spacing: Pixels,
    viewport: gpui::Size<Pixels>,
) -> gpui::Point<Pixels> {
    let center = anchor.center();
    let origin = match side {
        Side::Top => point(
            center.x - body.width / 2.,
            anchor.top() - spacing - body.height,
        ),
        Side::Bottom => point(center.x - body.width / 2., anchor.bottom() + spacing),
        Side::Left => point(
            anchor.left() - spacing - body.width,
            center.y - body.height / 2.,
        ),
        Side::Right => point(anchor.right() + spacing, center.y - body.height / 2.),
    };
    let padding = px(VIEWPORT_PADDING);
    let clamp = |value: Pixels, length: Pixels, limit: Pixels| {
        value.min(limit - padding - length).max(padding)
    };
    match side {
        Side::Top | Side::Bottom => point(clamp(origin.x, body.width, viewport.width), origin.y),
        Side::Left | Side::Right => point(origin.x, clamp(origin.y, body.height, viewport.height)),
    }
}

/// Top left of the 16x10 caret, before rotation. Its 16px box sits 5px over the edge and it rotates about that box's center.
fn caret_origin(anchor: Bounds<Pixels>, body: Bounds<Pixels>, side: Side) -> gpui::Point<Pixels> {
    let target = anchor.center();
    // Limits from `A` in module 160733.
    let reach_x = body.size.width / 2. - px(8.);
    let reach_y = body.size.height / 2. - px(8.);
    let center = body.center();
    let along_x = (target.x - center.x).max(-reach_x).min(reach_x);
    let along_y = (target.y - center.y).max(-reach_y).min(reach_y);
    let box_center = match side {
        // The box is above its target, so the caret hangs under the box.
        Side::Top => point(center.x + along_x, body.bottom() + px(3.)),
        Side::Bottom => point(center.x + along_x, body.top() - px(3.)),
        Side::Left => point(body.right() + px(3.), center.y + along_y + px(1.)),
        Side::Right => point(body.left() - px(3.), center.y + along_y + px(1.)),
    };
    point(box_center.x - px(8.), box_center.y - px(5.))
}

struct Placed {
    anchor: Bounds<Pixels>,
    side: Side,
    spacing: Pixels,
    body: AnyElement,
    caret: AnyElement,
    /// The scale the tooltip draws at (`.95` to 1 with its opacity, module 280336), about its body's centre.
    scale: f32,
    /// Optional shake offset (`568602.b`).
    shake: (f32, f32),
    /// The caret for the opposite side, when the tooltip may turn to it where its own side has no room (module
    /// 508382's `autoFlip`: floating-ui's `flip` with `viewportPadding` as its padding).
    inverted: Option<AnyElement>,
    /// Set in prepaint: the tooltip turned to the opposite side.
    flipped: bool,
}

impl IntoElement for Placed {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl Element for Placed {
    type RequestLayoutState = (LayoutId, LayoutId, Option<LayoutId>);
    type PrepaintState = gpui::Point<Pixels>;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let body = self.body.request_layout(window, cx);
        let caret = self.caret.request_layout(window, cx);
        let inverted = self
            .inverted
            .as_mut()
            .map(|inverted| inverted.request_layout(window, cx));
        let style = Style {
            position: Position::Absolute,
            display: Display::Flex,
            ..Style::default()
        };
        let layout = window.request_layout(style, [body, caret].into_iter().chain(inverted), cx);
        (layout, (body, caret, inverted))
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        (body, caret, inverted): &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let laid_body = window.layout_bounds(*body);
        let room = match self.side {
            Side::Top => {
                self.anchor.top() - self.spacing - laid_body.size.height >= px(VIEWPORT_PADDING)
            }
            Side::Bottom => {
                self.anchor.bottom() + self.spacing + laid_body.size.height
                    <= window.viewport_size().height - px(VIEWPORT_PADDING)
            }
            Side::Left | Side::Right => true,
        };
        self.flipped = !room && self.inverted.is_some();
        let (side, laid_caret) = match (self.flipped, *inverted) {
            (true, Some(inverted)) => (self.side.opposite(), window.layout_bounds(inverted)),
            _ => (self.side, window.layout_bounds(*caret)),
        };
        let origin = place(
            self.anchor,
            laid_body.size,
            side,
            self.spacing,
            window.viewport_size(),
        );
        let shake = point(px(self.shake.0), px(self.shake.1));
        let origin = point(origin.x + shake.x, origin.y + shake.y);
        let placed = Bounds::new(origin, laid_body.size);
        // An inline web embed under the tooltip steps aside while it shows (`web_frames.rs`); live stage surfaces
        // (`probe_stage`) stay visible so hovering call controls never hides an active Activity.
        super::web_frames::cover_tooltip(window.window_handle().window_id(), placed);
        let caret_at = caret_origin(self.anchor, placed, side);
        window.with_element_offset(origin - laid_body.origin, |window| {
            self.body.prepaint(window, cx);
        });
        let shown = match self.inverted.as_mut() {
            Some(inverted) if self.flipped => inverted,
            _ => &mut self.caret,
        };
        window.with_element_offset(caret_at - laid_caret.origin, |window| {
            shown.prepaint(window, cx);
        });
        placed.center()
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        centre: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let flipped = self.flipped;
        window.with_paint_scale(self.scale, *centre, |window| {
            self.body.paint(window, cx);
            match self.inverted.as_mut() {
                Some(inverted) if flipped => inverted.paint(window, cx),
                _ => self.caret.paint(window, cx),
            }
        });
    }
}

/// The floating wrapper of `placed_content`.
fn placed_box(anchor: Bounds<Pixels>, body: AnyElement) -> AnyElement {
    deferred(Placed {
        anchor,
        side: Side::Top,
        spacing: px(SPACING),
        body,
        caret: caret(Side::Top).into_any_element(),
        scale: 1.,
        shake: (0., 0.),
        inverted: Some(caret(Side::Bottom).into_any_element()),
        flipped: false,
    })
    .with_priority(200)
    .into_any_element()
}

/// Not in the pinned client: a tooltip over `anchor` whose content its caller draws,
/// in the tooltip's box and caret, opening at once without the spring. It opens below
/// the anchor when there is no room above (`autoFlip` of module 508382).
pub(super) fn placed_content(anchor: Bounds<Pixels>, content: AnyElement) -> AnyElement {
    placed_box(anchor, frame_unbounded().child(content).into_any_element())
}

impl Root {
    /// Like [`placed_content`], sized for richer card tooltips (a uniform 8px inset: `7px` padding and the `1px`
    /// border, no `MAX_WIDTH` clamp), for a card with things to click (module 502572): its body and caret take the
    /// pointer and keep the hover popout of `key` open (`hover_popout`).
    pub(super) fn placed_card_reachable(
        &self,
        key: SharedString,
        anchor: Bounds<Pixels>,
        content: AnyElement,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        use super::hover_popout::Region;
        let body = frame_unbounded().p(px(7.)).child(content);
        deferred(Placed {
            anchor,
            side: Side::Top,
            spacing: px(SPACING),
            body: self
                .hover_popout_region(key.clone(), Region::Body, body, cx)
                .into_any_element(),
            caret: self
                .hover_popout_region(
                    key.clone(),
                    Region::Caret,
                    // Extend the hit area 3px downward to meet `anchor.top()` (body.bottom + 8 + 3 = SPACING 11)
                    // without shifting the SVG caret or overlapping the icon below it.
                    div().pb(px(3.)).child(caret(Side::Top)),
                    cx,
                )
                .into_any_element(),
            scale: 1.,
            shake: (0., 0.),
            inverted: Some(
                self.hover_popout_region(key, Region::FlippedCaret, caret(Side::Bottom), cx)
                    .into_any_element(),
            ),
            flipped: false,
        })
        .with_priority(200)
        .into_any_element()
    }
}

fn caret(side: Side) -> impl IntoElement {
    caret_colored(side, "--background-surface-high", Some("--border-subtle"))
}

fn caret_colored(side: Side, fill: &'static str, stroke: Option<&'static str>) -> impl IntoElement {
    // The drawing points down; turn it to point at the target.
    let turn = match side {
        Side::Top => 0.,
        Side::Bottom => PI,
        Side::Left => -FRAC_PI_2,
        Side::Right => FRAC_PI_2,
    };
    let layer = |path: &'static str, tint: gpui::Rgba| {
        svg()
            .absolute()
            .w(px(16.))
            .h(px(10.))
            .path(path)
            .text_color(tint)
            .with_transformation(Transformation::rotate(Radians(turn)))
    };
    div()
        .relative()
        .flex_none()
        .w(px(16.))
        .h(px(10.))
        // The fill matches the body's plain `background-color`, opaque under a colour theme.
        .child(layer(
            "icons/tooltip_caret_fill.svg",
            super::settings::client_theme::solid(fill),
        ))
        .children(stroke.map(|s| layer("icons/tooltip_caret_stroke.svg", color(s))))
}

fn frame_unbounded() -> gpui::Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        // A 1px inset shadow in the original, so the border comes out of the padding.
        .px(px(11.))
        .py(px(7.))
        .rounded(px(8.))
        .border_1()
        .border_color(color("--border-subtle"))
        .bg(super::settings::client_theme::solid(
            "--background-surface-high",
        ))
        .shadow(vec![super::shadow_high()])
        .font_family(SANS)
        .font_features(kerning())
        .text_color(color("--text-default"))
}

fn frame() -> gpui::Div {
    frame_unbounded().max_w(px(MAX_WIDTH))
}

fn hex(token: &str) -> String {
    let rgba: Rgba = color(token);
    let byte = |value: f32| (value * 255.).round() as u8;
    format!(
        "#{:02x}{:02x}{:02x}",
        byte(rgba.r),
        byte(rgba.g),
        byte(rgba.b)
    )
}

fn paths_svg(paths: &[&str], fill: &str) -> String {
    paths
        .iter()
        .map(|path| format!(r#"<path fill="{fill}" fill-rule="evenodd" d="{path}"/>"#))
        .collect()
}

/// The table `V` in module 554783, dark theme: icon, foreground, background, size adjustment.
fn badge_svg(badge: Badge, premium: bool, side: u32) -> Option<String> {
    let open = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{side}" height="{side}" viewBox="0 0 {side} {side}">"#
    );
    if badge == Badge::Discoverable {
        let scale = side as f32 / 24.;
        return Some(format!(
            r#"{open}<g transform="scale({scale})"><path fill="{}" d="{}"/>{}</g></svg>"#,
            hex("--badge-inverted-background"),
            paths::WEB_BACKGROUND,
            paths_svg(paths::WEB_FOREGROUND, &hex("--badge-inverted-text")),
        ));
    }
    let white = "#ffffff".to_owned();
    let ((view_box, icon), foreground, background, adjust) = match badge {
        Badge::Staff => (paths::STAFF, white, hex("--green-360"), 0),
        Badge::Verified | Badge::VerifiedAndPartnered => {
            (paths::CHECK, white, hex("--green-360"), 0)
        }
        Badge::Partnered => (paths::PARTNER, white, hex("--brand-500"), 0),
        Badge::Community if premium => (paths::HOME, white, "url(#premium)".to_owned(), 2),
        Badge::Community => (paths::HOME, hex("--primary-500"), white, 2),
        Badge::Discoverable | Badge::None => return None,
    };
    let inner = (side as f32 * 0.75).floor() as u32 - adjust;
    let inset = (side as f32 - inner as f32) / 2.;
    let scale = side as f32 / 16.;
    Some(format!(
        r#"{open}<defs><linearGradient id="premium" gradientTransform="rotate(45)"><stop offset="0" stop-color="{}"/><stop offset="1" stop-color="{}"/></linearGradient></defs><g transform="scale({scale})"><path fill="{background}" fill-rule="evenodd" d="{}"/></g><svg x="{inset}" y="{inset}" width="{inner}" height="{inner}" viewBox="{view_box}">{}</svg></svg>"#,
        hex("--premium-tier-2-purple"),
        hex("--premium-tier-2-pink"),
        paths::FLOWER,
        paths_svg(icon, &foreground),
    ))
}

pub(super) fn badge_image(guild: &Guild) -> Option<Arc<Image>> {
    badge_image_sized(guild, 18)
}

/// The guild badge at `side` pixels for explicit badge kind and boost state (module 554783 table `V`).
pub(super) fn badge_image_for(badge: Badge, premium: bool, side: u32) -> Option<Arc<Image>> {
    let svg = badge_svg(badge, premium, side)?;
    Some(Arc::new(Image::from_bytes(
        ImageFormat::Svg,
        svg.into_bytes(),
    )))
}

/// The guild badge at `side` pixels (module 714991 `tr.A` takes a size).
pub(super) fn badge_image_sized(guild: &Guild, side: u32) -> Option<Arc<Image>> {
    badge_image_for(guild.badge(), guild.premium(), side)
}

impl Root {
    /// Records the bounds of its parent (it fills it) under `key` in `tip_anchors`, for popouts that open beside it.
    pub(super) fn anchor_probe(&self, key: impl Into<SharedString>) -> impl IntoElement {
        let anchors = self.tip_anchors.clone();
        let key: SharedString = key.into();
        canvas(
            move |bounds, _, _| {
                anchors.borrow_mut().insert(key.clone(), bounds);
            },
            |_, _, _, _| {},
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
    }

    /// Puts a tooltip on `target`: it opens on hover and closes on leave or any press, as module 402883 does.
    pub(super) fn with_tip(
        &self,
        key: impl Into<SharedString>,
        tip: Tip,
        target: impl IntoElement,
        cx: &mut Context<Self>,
    ) -> Stateful<gpui::Div> {
        let key: SharedString = key.into();
        let anchors = self.tip_anchors.clone();
        let (stored, hovered) = (key.clone(), key.clone());
        // A reachable tooltip outlives a press on its target: a reaction pill's popout stays while the reaction is
        // toggled (module 30492 `eS` leaves it open) and reads the new reactors.
        let held = tip.hold.is_some();
        div()
            .id(ElementId::Name(format!("tip-{key}").into()))
            .relative()
            .flex_none()
            .child(target)
            .child(
                canvas(
                    move |bounds, _, _| {
                        anchors.borrow_mut().insert(stored.clone(), bounds);
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            )
            .on_hover(cx.listener(move |this, inside: &bool, window, cx| {
                if *inside
                    && super::plugin_hooks::declutter::hides_button_tooltips()
                    && matches!(
                        tip.body,
                        Body::Text(_) | Body::Muted(_) | Body::Shortcut(..)
                    )
                {
                    this.tip_pending = None;
                    this.tip = None;
                    return;
                }
                let window = window.window_handle().window_id();
                if let Some(timing) = tip.hold {
                    this.hover_held_tip(hovered.clone(), &tip, timing, *inside, window, cx);
                    cx.notify();
                    return;
                }
                let menu_open = this.menu_open_for_tips();
                if *inside && !menu_open && tip.delay > 0 {
                    // The tooltip opens once the pointer has stayed; leaving or pressing first cancels it.
                    this.tip_pending = Some(hovered.clone());
                    let (key, tip, wait) = (hovered.clone(), tip.clone(), tip.delay);
                    cx.spawn(async move |this, cx| {
                        cx.background_executor()
                            .timer(std::time::Duration::from_millis(wait))
                            .await;
                        let _ = this.update(cx, |this, cx| {
                            if this.tip_pending.as_ref() != Some(&key)
                                || this.menu.is_some()
                                || this.context.open.is_some()
                                || this.rail_folders.menu.is_some()
                            {
                                this.tip_pending = None;
                                return;
                            }
                            this.tip_pending = None;
                            let anchor = this.tip_anchors.borrow().get(&key).copied();
                            this.tip = anchor.map(|anchor| {
                                Active::new(key.clone(), tip.clone(), anchor).in_window(window)
                            });
                            cx.notify();
                        });
                    })
                    .detach();
                } else if *inside && !menu_open {
                    let anchor = this.tip_anchors.borrow().get(&hovered).copied();
                    this.tip = anchor.map(|anchor| {
                        Active::new(hovered.clone(), tip.clone(), anchor).in_window(window)
                    });
                } else {
                    if this.tip_pending.as_ref() == Some(&hovered) {
                        this.tip_pending = None;
                    }
                    if this.tip.as_ref().is_some_and(|tip| tip.key == hovered) {
                        this.tip = None;
                    }
                }
                cx.notify();
            }))
            .capture_any_mouse_down(cx.listener(move |this, _, _, cx| {
                if held {
                    return;
                }
                this.tip = None;
                this.tip_pending = None;
                this.tip_hover.dismiss();
                this.tip_inner_hover = false;
                cx.notify();
            }))
    }

    /// Whether a menu is open, which keeps tooltips from opening.
    fn menu_open_for_tips(&self) -> bool {
        self.menu.is_some() || self.context.open.is_some() || self.rail_folders.menu.is_some()
    }

    /// The pointer entered or left the target `key` of a tooltip it can reach (`Tip::held`; module 30492 `eM` and
    /// `eU`): it opens after `timing.open`, and leaving closes it `timing.close` later unless the pointer reaches the
    /// box or comes back first.
    fn hover_held_tip(
        &mut self,
        key: SharedString,
        tip: &Tip,
        timing: super::hover_popout::Timing,
        inside: bool,
        window: WindowId,
        cx: &mut Context<Self>,
    ) {
        // A press or another tooltip took this one down: its hold starts over.
        if self.tip_hover.shown(&key) && self.tip.as_ref().is_none_or(|active| active.key != key) {
            self.tip_hover.dismiss();
        }
        let wait = if inside {
            if self.menu_open_for_tips() {
                return;
            }
            self.close_other_held_tip(&key, cx);
            let on_screen = self.tip.as_ref().is_some_and(|active| active.key == key);
            self.tip_hover
                .enter_trigger_on_screen(key.clone(), timing, on_screen)
        } else {
            self.tip_hover.leave_trigger(&key)
        };
        let open = Some((tip.clone(), window));
        self.sync_held_tip(&key, open.clone());
        self.schedule_held_tip(wait, key, open, cx);
    }

    /// A reachable tooltip of another target is on screen while the pointer enters `key`: it closes after its own
    /// close delay, as it would once the pointer had left it.
    fn close_other_held_tip(&mut self, key: &SharedString, cx: &mut Context<Self>) {
        let Some(active) = self.tip.as_ref().filter(|active| active.key != *key) else {
            return;
        };
        let Some(timing) = active.tip.hold else {
            return;
        };
        let other = active.key.clone();
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(timing.close))
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.tip.as_ref().is_some_and(|active| active.key == other)
                    && !this.tip_hover.shown(&other)
                {
                    this.tip = None;
                    this.tip_inner_hover = false;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Puts the reachable tooltip of `key` on screen or takes it down, as `tip_hover` has it. `open` is the tooltip
    /// to show; without it only a close applies.
    fn sync_held_tip(&mut self, key: &SharedString, open: Option<(Tip, WindowId)>) {
        if self.tip_hover.shown(key) {
            if self.tip.as_ref().is_none_or(|active| active.key != *key)
                && let Some((tip, window)) = open
            {
                let anchor = self.tip_anchors.borrow().get(key).copied();
                self.tip =
                    anchor.map(|anchor| Active::new(key.clone(), tip, anchor).in_window(window));
            }
        } else if self.tip.as_ref().is_some_and(|active| active.key == *key) {
            self.tip = None;
            self.tip_inner_hover = false;
        }
    }

    /// Runs a wait of `tip_hover`, then applies it.
    fn schedule_held_tip(
        &mut self,
        wait: Option<super::hover_popout::Wait>,
        key: SharedString,
        open: Option<(Tip, WindowId)>,
        cx: &mut Context<Self>,
    ) {
        let Some(wait) = wait else {
            return;
        };
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(wait.millis))
                .await;
            let _ = this.update(cx, |this, cx| {
                if !this.tip_hover.fire(wait.generation) {
                    return;
                }
                if this.tip_hover.shown(&key) && this.menu_open_for_tips() {
                    this.tip_hover.dismiss();
                }
                this.sync_held_tip(&key, open);
                cx.notify();
            });
        })
        .detach();
    }

    /// The pointer entered or left the box of the reachable tooltip `key` (`onMouseEnter: eP`, `onMouseLeave: eU`).
    fn hover_held_tip_box(&mut self, key: SharedString, inside: bool, cx: &mut Context<Self>) {
        use super::hover_popout::Region;
        if inside {
            self.tip_hover.enter_popout(&key, Region::Body);
        } else {
            let wait = self.tip_hover.leave_popout(&key, Region::Body);
            self.schedule_held_tip(wait, key, None, cx);
        }
    }

    pub(super) fn hovered_rail_guild(&self) -> Option<Id> {
        match &self.tip.as_ref()?.tip.body {
            Body::Guild(id) => Some(*id),
            _ => None,
        }
    }

    fn tip_body(&self, body: &Body) -> Option<AnyElement> {
        Some(match body {
            Body::Text(text) => frame()
                .text_size(px(14.))
                .line_height(px(18.))
                .font_weight(FontWeight(500.))
                .text_center()
                .child(div().max_w(px(MAX_WIDTH - 24.)).child(
                    // A name or status with emoji in it shows Discord's pictures (`.emoji`, 1.375em).
                    match self.emoji_text(
                        text,
                        (14., 500., 19.25),
                        18.,
                        super::hsla("--text-default"),
                    ) {
                        Some(line) => line.into_any_element(),
                        None => text.clone().into_any_element(),
                    },
                ))
                .into_any_element(),
            Body::Green(text) => frame()
                .bg(color("--green-360"))
                .border_color(color("--green-360"))
                .text_color(color("--white"))
                .text_size(px(14.))
                .line_height(px(16.))
                .font_weight(FontWeight(500.))
                .text_center()
                .child(div().max_w(px(MAX_WIDTH - 24.)).child(text.clone()))
                .into_any_element(),
            Body::Muted(text) => frame()
                .text_size(px(14.))
                .line_height(px(18.))
                .text_color(color("--text-muted"))
                .child(div().max_w(px(MAX_WIDTH - 24.)).child(text.clone()))
                .into_any_element(),
            Body::Heading(text) => frame()
                .text_size(px(16.))
                .line_height(px(20.))
                .font_weight(FontWeight(600.))
                .child(div().max_w(px(MAX_WIDTH - 24.)).child(text.clone()))
                .into_any_element(),
            // Module 683063 `u` without an asset: `richTooltipContent_xlDuA-` (up to 272px, 8px by 12px inside) holds
            // `textContent_xlDuA-` (a column, centred under `noAsset_xlDuA-`): the `body-sm/medium` title over the
            // `body-sm/normal` body in `text-subtle`.
            Body::Rich(title, body) => frame()
                .max_w(px(272.))
                .flex_col()
                .text_center()
                .text_size(px(14.))
                .line_height(px(18.))
                .child(
                    div()
                        .max_w(px(272. - 24.))
                        .font_weight(FontWeight(500.))
                        .child(title.clone()),
                )
                .child(
                    div()
                        .max_w(px(272. - 24.))
                        .text_color(color("--text-subtle"))
                        .child(body.clone()),
                )
                .into_any_element(),
            Body::DirectMessage(channel) => frame()
                .child(self.dm_tooltip_body(*channel))
                .into_any_element(),
            Body::VoiceChannel {
                channel,
                locked,
                members,
            } => {
                let avatars: Vec<AnyElement> = members
                    .iter()
                    .take(13)
                    .enumerate()
                    .map(|(index, user)| {
                        let picture = self.stores.users.get(user).and_then(|user| {
                            self.images.get(&super::avatar_source(user).0).cloned()
                        });
                        div()
                            .size(px(18.))
                            .flex_none()
                            .rounded_full()
                            .overflow_hidden()
                            .bg(color("--brand-500"))
                            .when(index > 0, |avatar| avatar.ml(px(-4.)))
                            .when_some(picture, |avatar, picture| {
                                avatar.child(img(picture).size(px(18.)).rounded_full())
                            })
                            .into_any_element()
                    })
                    .collect();
                frame()
                    .max_w(px(MAX_WIDTH))
                    .flex_col()
                    .items_start()
                    .gap(px(6.))
                    .text_size(px(14.))
                    .line_height(px(18.))
                    .font_weight(FontWeight(700.))
                    .child("In Voice Chat")
                    .child(channel.clone())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(
                                svg()
                                    .path(if *locked {
                                        "icons/plugin_uvs_locked.svg"
                                    } else {
                                        "icons/plugin_uvs_speaker.svg"
                                    })
                                    .size(px(18.))
                                    .flex_none()
                                    .text_color(color("--interactive-icon-default")),
                            )
                            .child(div().flex().children(avatars)),
                    )
                    .into_any_element()
            }
            Body::GuildTitle { guild, title } => {
                let picture = self.images.get(&format!("guild:{guild}")).cloned();
                let acronym = self
                    .stores
                    .guild(*guild)
                    .map(|known| Guild::acronym_of(&known.name))
                    .unwrap_or_default();
                frame()
                    .max_w(px(272.))
                    .gap(px(8.))
                    .child(
                        // `guildTooltipIcon_OC_CcB`: the icon with `--radius-sm` corners.
                        div()
                            .size(px(24.))
                            .flex_none()
                            .rounded(px(8.))
                            .overflow_hidden()
                            .bg(color("--background-base-lowest"))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(10.))
                            .line_height(px(12.))
                            .font_weight(FontWeight(500.))
                            .when_some(picture.clone(), |this, picture| {
                                this.child(img(picture).size(px(24.)))
                            })
                            .when(picture.is_none(), |this| this.child(acronym)),
                    )
                    .child(
                        div()
                            .min_w(px(0.))
                            .text_size(px(14.))
                            .line_height(px(18.))
                            .font_weight(FontWeight(500.))
                            .child(title.clone()),
                    )
                    .into_any_element()
            }
            Body::Emoji(name, hint) => frame()
                .flex_col()
                .text_center()
                .child(
                    div()
                        .max_w(px(MAX_WIDTH - 24.))
                        .text_size(px(14.))
                        .line_height(px(18.))
                        .font_weight(FontWeight(500.))
                        .text_color(color("--text-strong"))
                        .child(name.clone()),
                )
                .child(
                    div()
                        .max_w(px(MAX_WIDTH - 24.))
                        .text_size(px(12.))
                        .line_height(px(16.))
                        .text_color(color("--text-default"))
                        .child(hint.clone()),
                )
                .into_any_element(),
            Body::Badge {
                image,
                eyebrow,
                title,
                body,
            } => {
                let art = image.as_ref().and_then(|key| self.images.get(key)).cloned();
                // `content_2dzrtJ`: 12px at the sides, 16 above the art and below the text; the 1px ring is the
                // card's border here, so each is one less.
                div()
                    .flex()
                    .flex_none()
                    .flex_col()
                    .items_center()
                    .w(px(200.))
                    .px(px(11.))
                    .pt(px(15.))
                    .pb(px(15.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(color("--border-subtle"))
                    .bg(super::settings::client_theme::solid(
                        "--background-surface-high",
                    ))
                    .shadow(vec![super::shadow_high()])
                    .font_family(SANS)
                    .font_features(kerning())
                    .text_color(color("--text-default"))
                    // `graphic_2dzrtJ`: 64 high at the catalog's 25:16 shape.
                    .child(
                        div()
                            .h(px(64.))
                            .w(px(99.84))
                            .flex_none()
                            .children(art.map(|art| img(art).w(px(99.84)).h(px(64.)))),
                    )
                    // `titleGroup_2dzrtJ`: 16 below the art, 4 between lines.
                    .child(
                        div()
                            .mt(px(16.))
                            .w_full()
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap(px(4.))
                            .text_center()
                            .children(eyebrow.clone().map(|eyebrow| {
                                div()
                                    .text_size(px(14.))
                                    .line_height(px(18.))
                                    .font_weight(FontWeight(500.))
                                    .text_color(color("--text-subtle"))
                                    .child(eyebrow)
                            }))
                            .child(
                                div()
                                    .font_family(super::nitro::NITRO_FONT)
                                    .italic()
                                    .text_size(px(16.))
                                    .line_height(px(16.))
                                    .font_weight(FontWeight(900.))
                                    .text_color(color("--text-strong"))
                                    .child(title.to_uppercase()),
                            )
                            .children(body.clone().map(|body| {
                                div()
                                    .text_size(px(14.))
                                    .line_height(px(18.))
                                    .font_weight(FontWeight(500.))
                                    .text_color(color("--text-subtle"))
                                    .child(body)
                            })),
                    )
                    .into_any_element()
            }
            Body::Shortcut(text, bind) => frame()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .gap(px(4.))
                        .text_center()
                        .child(
                            div()
                                .max_w(px(MAX_WIDTH - 24.))
                                .text_size(px(14.))
                                .line_height(px(18.))
                                .font_weight(FontWeight(500.))
                                .child(text.clone()),
                        )
                        .child(super::keyboard::help::combo(bind)),
                )
                .into_any_element(),
            Body::Sticker(name) => frame()
                .text_size(px(14.))
                .line_height(px(18.))
                .font_weight(FontWeight(500.))
                .child(
                    div()
                        .max_w(px(MAX_WIDTH - 24.))
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .child(
                            div()
                                .mr(px(2.))
                                .child(icon("sticker_small", 16., "--text-default")),
                        )
                        .child(name.clone()),
                )
                .into_any_element(),
            Body::StreamViewers {
                channel,
                viewers,
                interactive,
            } => self.stream_viewers_popout(*channel, viewers, *interactive)?,
            Body::Reaction {
                emoji,
                fetch_key,
                label,
                count,
                burst,
                channel,
                message,
                route,
                reactions,
            } => {
                let guild = self.reaction_guild(*channel);
                let names = super::reaction_tip::names_with(
                    self.fetched.get(fetch_key)?,
                    |user| self.reactor_hidden(user.id),
                    |user| {
                        // Not in the pinned client: ShowMeYourName's names (`plugin_hooks/show_me_your_name.rs`).
                        self.smyn_first_name(
                            user,
                            guild,
                            super::plugin_hooks::show_me_your_name::Place::Reactions,
                        )
                        .unwrap_or_else(|| self.reactor_display_name(*channel, user))
                    },
                );
                // The pill's count as it is now (`r?.count`, `r?.burst_count` of the message), so a reaction
                // toggled while the popout is open reads at once.
                let count = self
                    .stores
                    .messages
                    .get(channel)
                    .and_then(|list| list.iter().find(|known| known.id == *message))
                    .and_then(|known| {
                        known
                            .reactions
                            .iter()
                            .find(|reaction| super::reaction_route_name(reaction) == *route)
                    })
                    .map_or(*count, |reaction| {
                        let live = if burst.is_some() {
                            reaction.burst_count
                        } else {
                            reaction.count
                        };
                        live as usize
                    });
                let runs = super::reaction_tip::runs(label, &names, count, burst.is_some())?;
                // `reactionTooltipInner:hover a`: the link is underlined while the pointer is on the emoji and text.
                let hovered = self.tip_inner_hover;
                let mut text = String::new();
                let mut highlights = Vec::new();
                for (run, link) in runs {
                    let start = text.len();
                    text.push_str(&run);
                    if link {
                        highlights.push((
                            start..text.len(),
                            gpui::HighlightStyle {
                                color: Some(color("--text-link").into()),
                                underline: hovered.then(|| gpui::UnderlineStyle {
                                    thickness: px(1.),
                                    ..Default::default()
                                }),
                                ..Default::default()
                            },
                        ));
                    }
                }
                let text = gpui::StyledText::new(text).with_highlights(highlights);
                let animate = self.pref_on("animate_emojis", true) && !super::motion::reduced();
                let image = self
                    .images
                    .get(emoji)
                    .or_else(|| {
                        emoji.strip_prefix("emoji-id:").and_then(|id| {
                            animate
                                .then(|| self.images.get(&format!("custom-animated:{id}")))
                                .flatten()
                                .or_else(|| self.images.get(&format!("custom:{id}")))
                        })
                    })
                    .cloned();
                let scale = self.ui_scale.get().max(1.);
                let pixels = (32. * scale).round().max(1.) as u32;
                // `reactionTooltipInner_5l5ajC` (or `burstReactionTooltipMessage_5l5ajC` in
                // `burstReactionTooltipInner_5l5ajC`): the emoji and the sentence, which open the Reactions modal.
                let root = self.weak.clone();
                let (channel, message_id, burst_kind) = (*channel, *message, burst.is_some());
                let click_route = route.clone();
                let opened_with = reactions.clone();
                let hover_root = self.weak.clone();
                let message = div()
                    .id("reaction-tooltip-inner")
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .on_hover(move |inside: &bool, _, cx| {
                        let inside = *inside;
                        let _ = hover_root.update(cx, |this, cx| {
                            if this.tip_inner_hover != inside {
                                this.tip_inner_hover = inside;
                                cx.notify();
                            }
                        });
                    })
                    .on_click(move |_, _, cx| {
                        let _ = root.update(cx, |this, cx| {
                            this.open_reactions_from_tip(
                                channel,
                                message_id,
                                &click_route,
                                burst_kind,
                                if opened_with.is_empty() {
                                    vec![super::reaction_tip::pill_reaction(
                                        &click_route,
                                        burst_kind,
                                        count,
                                    )]
                                } else {
                                    opened_with.to_vec()
                                },
                                cx,
                            );
                        });
                    })
                    .child(
                        div()
                            .relative()
                            .size(px(32.))
                            .flex_none()
                            .overflow_hidden()
                            .children(image.map(|image| {
                                if animate && super::gif_tiles::animated(image.bytes()) {
                                    self.media_tile_weak(
                                        &format!("reaction-tip-{emoji}"),
                                        image,
                                        super::gif_tiles::TileLook {
                                            pixels: (pixels, pixels),
                                            radius: 0.,
                                            cover: false,
                                            post: None,
                                            wanted: true,
                                        },
                                    )
                                } else {
                                    gpui::img(image).size(px(32.)).into_any_element()
                                }
                            })),
                    )
                    .child(
                        div()
                            .ml(px(12.))
                            .min_w(px(0.))
                            .text_size(px(14.))
                            .line_height(px(18.))
                            .font_weight(FontWeight(400.))
                            .child(text),
                    );
                // `reactionTooltip_5l5ajC`.
                div()
                    .flex()
                    .flex_col()
                    .flex_none()
                    .max_w(px(288.))
                    .p(px(16.))
                    .overflow_hidden()
                    .rounded(px(4.))
                    .bg(super::settings::client_theme::solid(
                        "--background-surface-high",
                    ))
                    .shadow(vec![super::shadow_border(), super::shadow_high()])
                    .font_family(SANS)
                    .font_features(kerning())
                    .text_color(color("--text-default"))
                    .child(message)
                    .children(burst.map(|prompt| {
                        let root = self.weak.clone();
                        let route = route.clone();
                        burst_prompt(prompt, move |cx| {
                            let _ = root.update(cx, |this, cx| {
                                this.add_burst_from_tip(channel, message_id, &route, cx);
                            });
                        })
                    }))
                    .into_any_element()
            }
            Body::Guild(id) => {
                let guild = self.stores.guild(*id)?;
                // Not in the pinned client: MemberCount's counts under the name (`plugin_hooks/member_count.rs`).
                let counts = self.member_count_tooltip(*id);
                // Module 396655 `ih`: "Invites paused for this server" under the name (`u = nq.Ig(guild)`, module
                // 347951: paused, and the account may manage the server).
                let paused = match self.invites_pause_state(*id) {
                    (true, true) => Some(
                        div()
                            .mt(px(2.))
                            .text_size(px(14.))
                            .line_height(px(18.))
                            .font_weight(FontWeight(500.))
                            .text_color(color("--text-default"))
                            .child(dc_intl::t("2n0/Fk")),
                    ),
                    _ => None,
                };
                let guild_rows = self.guild_tooltip_rows(guild);
                let rows = self.guild_tooltip_lines(*id, &guild_rows);
                let has_rows = !rows.is_empty();
                let muted = self.stores.guild_settings.guilds.get(id).filter(|s| {
                    dc_state::guild_settings::mute_active(s.muted, s.mute_end, chrono::Utc::now())
                });
                frame()
                    .flex_col()
                    .items_start()
                    .child(
                        div()
                            .max_w(px(MAX_WIDTH - 24.))
                            .flex()
                            .items_start()
                            .text_size(px(16.))
                            .line_height(px(20.))
                            .font_weight(FontWeight(600.))
                            .children(badge_image(guild).map(|badge| {
                                img(badge).flex_none().mt(px(2.)).mr(px(8.)).size(px(18.))
                            }))
                            .child(div().min_w(px(0.)).line_clamp(2).child(guild.name.clone())),
                    )
                    .children(rows.into_iter().map(|row| div().mt(px(8.)).child(row)))
                    .children(muted.map(|s| {
                        div()
                            .mt(px(if has_rows { 8. } else { 4. }))
                            .text_size(px(12.))
                            .text_color(color("--text-muted"))
                            .child(
                                s.mute_end
                                    .map(super::notify::muted_until)
                                    .unwrap_or_else(|| dc_intl::t!("fpKdS1").to_owned()),
                            )
                    }))
                    .children(paused)
                    .children(counts)
                    .into_any_element()
            }
        })
    }

    /// The tooltips on screen: the one under the pointer and any that is still leaving. Module 280336 runs
    /// `useTransition` with `{tension: 2400, friction: 52}`, from `{scale: .95, opacity: 0}` to `{1, 1}`; the opacity
    /// of that spring fades the body and caret, and its scale is painted about the body's centre (`Placed`). Under
    /// reduced motion the
    /// official `from` and `leave` keep scale 1 and still fade, which is what this does.
    pub(super) fn tip_layer(&self) -> Vec<AnyElement> {
        self.tip_layer_in(None)
    }

    /// The window the call is popped out to, if it is.
    fn popout_window(&self) -> Option<WindowId> {
        self.vv
            .popout
            .map(|handle| gpui::AnyWindowHandle::from(handle).window_id())
    }

    /// A window is closing: its tooltip goes with it.
    pub(super) fn drop_tips_of(&mut self, window: WindowId) {
        if self
            .tip
            .as_ref()
            .is_some_and(|tip| tip.window == Some(window))
        {
            self.tip = None;
            self.tip_pending = None;
        }
    }

    /// The tooltips of the window `layer` (`None` for the main window): those whose element was hovered there.
    pub(super) fn tip_layer_in(&self, layer: Option<WindowId>) -> Vec<AnyElement> {
        let popout = self.popout_window();
        let frames: Vec<(Active, f32)> = TIPS.with(|tips| {
            let mut tips = tips.borrow_mut();
            let wanted = self.tip.as_ref();
            for (key, presence) in tips.iter_mut() {
                if wanted.is_none_or(|active| active.key != *key) {
                    presence.set(None);
                }
            }
            if let Some(active) = wanted {
                match tips.iter_mut().find(|(key, _)| *key == active.key) {
                    Some((_, presence)) => presence.set(Some(active.clone())),
                    None => {
                        let mut presence = Presence::new(
                            &("tooltip", active.key.clone()),
                            Drive::Spring(presets::TOOLTIP),
                        );
                        presence.set(Some(active.clone()));
                        tips.push((active.key.clone(), presence));
                    }
                }
            }
            let mut frames = Vec::new();
            tips.retain_mut(|(_, presence)| match presence.frame() {
                Some(frame) => {
                    frames.push(frame);
                    true
                }
                None => false,
            });
            frames
        });
        frames
            .into_iter()
            .filter(|(active, _)| drawn_in(active.window, layer, popout))
            .filter_map(|(active, progress)| {
                let body = self.tip_body(&active.tip.body)?;
                let opacity = progress.clamp(0., 1.);
                let body = div().child(body).opacity(opacity);
                // A reachable tooltip takes the pointer, and holds itself open while the pointer is on it.
                let body = if active.tip.hold.is_some() {
                    let root = self.weak.clone();
                    let key = active.key.clone();
                    div()
                        .id(ElementId::Name(format!("held-tip-{key}").into()))
                        .occlude()
                        .on_hover(move |inside: &bool, _, cx| {
                            let (inside, key) = (*inside, key.clone());
                            let _ = root.update(cx, |this, cx| {
                                this.hover_held_tip_box(key, inside, cx);
                            });
                        })
                        .child(body)
                        .into_any_element()
                } else {
                    body.into_any_element()
                };
                let has_caret = !matches!(
                    active.tip.body,
                    Body::Reaction { .. } | Body::StreamViewers { .. }
                );
                let is_green = matches!(active.tip.body, Body::Green(_));
                let caret = div()
                    .when(has_caret, |this| {
                        if is_green {
                            this.child(caret_colored(active.tip.side, "--green-360", None))
                        } else {
                            this.child(caret(active.tip.side))
                        }
                    })
                    .opacity(opacity)
                    .into_any_element();
                Some(
                    deferred(Placed {
                        anchor: active.anchor,
                        side: active.tip.side,
                        spacing: px(active.tip.spacing),
                        body,
                        caret,
                        scale: if super::motion::reduced() {
                            1.
                        } else {
                            0.95 + 0.05 * progress
                        },
                        shake: active.tip.shake,
                        // The viewers popout turns to the other side where its own has no room (module 265872
                        // `autoInvert`); it has no caret to turn with it.
                        inverted: matches!(active.tip.body, Body::StreamViewers { .. })
                            .then(|| div().into_any_element()),
                        flipped: false,
                    })
                    .with_priority(230)
                    .into_any_element(),
                )
            })
            .collect()
    }
}

thread_local! {
    /// One presence per tooltip key, so a tooltip that is leaving fades while the next one comes in.
    static TIPS: RefCell<Vec<(SharedString, Presence<Active>)>> = const { RefCell::new(Vec::new()) };
}

#[cfg(test)]
mod tests {
    use super::{Side, caret_origin, drawn_in, place};
    use gpui::{Bounds, WindowId, point, px, size};

    #[test]
    fn a_tooltip_shows_in_the_window_that_was_hovered_and_nowhere_else() {
        let main = Some(WindowId::from(1));
        let popout = Some(WindowId::from(2));
        // Hovered in the popped-out call window: only that window's layer draws it.
        assert!(drawn_in(popout, popout, popout));
        assert!(!drawn_in(popout, None, popout));
        // Hovered in the main window, or placed by its owner there: only the main layer.
        for tip in [main, None] {
            assert!(drawn_in(tip, None, popout));
            assert!(!drawn_in(tip, popout, popout));
        }
        // Without a popped-out window everything is the main window's.
        assert!(drawn_in(main, None, None));
        assert!(drawn_in(None, None, None));
    }

    fn anchor() -> Bounds<gpui::Pixels> {
        Bounds::new(point(px(16.), px(137.)), size(px(40.), px(40.)))
    }

    #[test]
    fn the_guild_tooltip_lands_where_the_capture_has_it() {
        let viewport = size(px(1280.), px(720.));
        let body = size(px(200.), px(56.));
        let origin = place(anchor(), body, Side::Right, px(12.), viewport);
        assert_eq!(origin, point(px(68.), px(129.)));
        let caret = caret_origin(anchor(), Bounds::new(origin, body), Side::Right);
        // Unrotated box of the capture's caret, which turns into 60..70 by 150..166.
        assert_eq!(caret, point(px(57.), px(153.)));
    }

    #[test]
    fn a_tooltip_at_the_window_edge_slides_in() {
        let viewport = size(px(300.), px(720.));
        let target = Bounds::new(point(px(280.), px(10.)), size(px(20.), px(20.)));
        let origin = place(
            target,
            size(px(100.), px(34.)),
            Side::Bottom,
            px(11.),
            viewport,
        );
        assert_eq!(origin.x, px(192.));
    }
}

#[cfg(all(test, feature = "capture"))]
mod layout_tests {
    use super::frame_unbounded;
    use gpui::{
        Bounds, Context, IntoElement, Pixels, Render, Window, canvas, div, prelude::*, px, size,
    };
    use std::{cell::Cell, rc::Rc};

    type Probe = Rc<Cell<Option<Bounds<Pixels>>>>;

    fn probe(slot: Probe) -> impl IntoElement {
        canvas(move |bounds, _, _| slot.set(Some(bounds)), |_, _, _, _| {})
            .absolute()
            .inset_0()
    }

    struct UnboundedFrameProbe {
        card_outer: Probe,
        card_inner: Probe,
        wide_outer: Probe,
    }

    impl Render for UnboundedFrameProbe {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .flex()
                .flex_col()
                .items_start()
                .child(
                    div()
                        .relative()
                        .child(
                            frame_unbounded().p(px(7.)).child(
                                div()
                                    .relative()
                                    .w(px(252.))
                                    .h(px(120.))
                                    .child(probe(self.card_inner.clone())),
                            ),
                        )
                        .child(probe(self.card_outer.clone())),
                )
                .child(
                    div()
                        .relative()
                        .child(frame_unbounded().child(div().w(px(280.)).h(px(24.))))
                        .child(probe(self.wide_outer.clone())),
                )
        }
    }

    #[gpui::test]
    fn unbounded_tooltip_frame_fits_cards_and_wide_content_without_clipping(
        cx: &mut gpui::TestAppContext,
    ) {
        let (card_outer, card_inner, wide_outer) =
            (Probe::default(), Probe::default(), Probe::default());
        let view = UnboundedFrameProbe {
            card_outer: card_outer.clone(),
            card_inner: card_inner.clone(),
            wide_outer: wide_outer.clone(),
        };
        cx.open_window(size(px(600.), px(400.)), |_, _| view);
        cx.run_until_parked();
        let card_outer = card_outer.get().expect("card frame laid out");
        let card_inner = card_inner.get().expect("card inner laid out");
        let wide_outer = wide_outer.get().expect("wide frame laid out");
        assert_eq!(card_outer.size.width, px(268.));
        assert!(card_inner.right() <= card_outer.right());
        assert_eq!(wide_outer.size.width, px(304.));
    }
}
