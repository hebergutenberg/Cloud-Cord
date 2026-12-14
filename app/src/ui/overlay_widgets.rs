//! What the overlay window draws (module 427830 and the widgets of module 415173), in the Onyx theme.
//!
//! - The scrim (`overlayBackground_APCwFf`): `--background-scrim`, its opacity eased over 0.2 s (`ease`) between
//!   locked (0) and unlocked (1). A press on it locks the overlay again.
//! - The top-right toolbar while unlocked (`topRightContainer_APCwFf`, 24 px from the top and the end, 8 px apart):
//!   the small button group Widgets / Hide All / Reset Default Layout (`overlay-secondary`), then the Report and
//!   Close buttons (`buttonContainer_kay3av`: a 48 px circle, Close with its keybind under it).
//! - Each widget in its drag container (`wrapper_yjvjn7`, module 129537): 8 px padding and a 2 px dashed border,
//!   both transparent while locked; unlocked the box is `rgba(0,0,0,.16)` with a `hsla(0,0%,100%,.16)` border, and its
//!   extras (`extras_yjvjn7`) sit 10 px under it, or above it when the widget is anchored to the bottom: the title pill
//!   (`titleWrapper_Ry5oWJ`) and the 24 px buttons Settings, pin (Show/Hide window in game) and Hide widget
//!   (`button_Ry5oWJ`). They fade in over 0.3 s `cubic-bezier(.16,1,.3,1)` from 6 px up. A widget that is not pinned
//!   is hidden while locked (`visibility: hidden`).
//! - The empty state when every widget is gone (`emptyState_fzU3RU`): "No widgets on screen".
//! - The notifications widget (`container_jlSvwJ`) and its toasts (`animationWrapper_yoCgi_`, module 376113).

use super::Root;
use super::overlay::{Footer, Rich, Toast, ToastAction, keycaps, onyx};
use dc_overlay::drag::{self, Container, Drag, Operation};
use dc_overlay::layout::{self, Anchor, Widget};
use dc_overlay::notify;
use gpui::{
    AnyElement, Bounds, Context, FontWeight, IntoElement, Pixels, Rgba, canvas, div, img,
    prelude::*, px, relative, rgba, svg,
};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

/// `bgShade_Ry5oWJ`: `rgba(19,19,24,.9)` with a `hsla(0,0%,100%,.08)` border.
const SHADE: u32 = 0x131318e6;
const SHADE_BORDER: u32 = 0xffffff14;
/// `button_kay3av` and `keybind_kay3av`: `rgba(19,19,24,.8)`; hovered `rgba(28,29,35,.8)`.
const ROUND: u32 = 0x131318cc;
const ROUND_HOVER: u32 = 0x1c1d23cc;
/// `wrapper_yjvjn7.unlocked`: `rgba(0,0,0,.16)` and `hsla(0,0%,100%,.16)`.
const BOX: u32 = 0x00000029;
const BOX_BORDER: u32 = 0xffffff29;
/// `animationWrapper_yoCgi_`: `#131318`; hovered when clickable `rgba(28,29,35,.95)`.
const TOAST: u32 = 0x131318ff;
const TOAST_HOVER: u32 = 0x1c1d23f2;

/// The scrim's transition: `opacity .2s ease`.
pub(super) const SCRIM: super::motion::Css =
    super::motion::Css::new(200., super::motion::Ease::Ease);
/// The extras' transition: `opacity .3s cubic-bezier(.16,1,.3,1)`, and under `.full-motion` the 6 px rise over 0.3 s
/// `ease-out`.
pub(super) const EXTRAS: super::motion::Ease = super::motion::Ease::Bezier(0.16, 1., 0.3, 1.);
pub(super) const EXTRAS_MS: f64 = 300.;

/// Records an element's bounds in the overlay window under `key`.
pub(super) fn probe(
    bounds: &Rc<RefCell<HashMap<String, Bounds<Pixels>>>>,
    key: String,
) -> impl IntoElement {
    let bounds = bounds.clone();
    canvas(
        move |area, _, _| {
            bounds.borrow_mut().insert(key.clone(), area);
        },
        |_, _, _, _| {},
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

fn icon(name: &str, size: f32, tint: Rgba) -> gpui::Svg {
    svg()
        .path(format!("icons/{name}.svg"))
        .size(px(size))
        .flex_none()
        .text_color(tint)
}

/// A pixel anchor as the element's position.
fn placed<E: Styled + FluentBuilder>(element: E, anchor: Anchor) -> E {
    element
        .when_some(anchor.left, |this, left| this.left(px(left)))
        .when_some(anchor.right, |this, right| this.right(px(right)))
        .when_some(anchor.top, |this, top| this.top(px(top)))
        .when_some(anchor.bottom, |this, bottom| this.bottom(px(bottom)))
}

/// What one widget's frame needs from the overlay state.
pub(super) struct Frame {
    pub locked: bool,
    pub width: f32,
    pub height: f32,
    /// 0 to 1: how far the unlocked look has come in.
    pub unlocked: f32,
    /// The extras' rise in px (6 at the start of the fade, 0 at rest).
    pub rise: f32,
}

impl Root {
    /// `Z` of module 427830: a 48 px round button, the keybind under it when there is one.
    fn overlay_round_button(
        &self,
        id: &'static str,
        name: &'static str,
        keybind: Option<String>,
        on_click: impl Fn(&mut Root, &mut Context<Root>) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .flex()
            .flex_col()
            .items_center()
            .child(
                div()
                    .id(id)
                    .size(px(48.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .border_1()
                    .border_color(onyx("--border-subtle"))
                    .bg(rgba(ROUND))
                    .text_color(onyx("--interactive-text-default"))
                    .cursor_pointer()
                    .hover(|style| {
                        style
                            .bg(rgba(ROUND_HOVER))
                            .text_color(onyx("--interactive-text-hover"))
                    })
                    .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        on_click(this, cx);
                        cx.notify();
                    }))
                    .child(
                        svg()
                            .path(format!("icons/{name}.svg"))
                            .size(px(24.))
                            .text_color(onyx("--interactive-text-default")),
                    ),
            )
            .when_some(keybind, |this, keybind| {
                this.child(
                    div()
                        .mt(px(4.))
                        .px(px(4.))
                        .py(px(2.))
                        .rounded(px(8.))
                        .border_1()
                        .border_color(onyx("--border-subtle"))
                        .bg(rgba(ROUND))
                        .text_size(px(10.))
                        .line_height(px(12.))
                        .font_weight(FontWeight(600.))
                        .text_color(onyx("--interactive-text-default"))
                        .whitespace_nowrap()
                        .child(keybind),
                )
            })
            .into_any_element()
    }

    /// A `size: "sm"` button of the toolbar's group: 32 px high, 4/12 px padding, a 16 px icon 4 px from its text in
    /// `body-sm/medium`, 8 px corners, the `overlay-secondary` (or `overlay-primary`) colours.
    fn overlay_small_button(
        &self,
        id: &'static str,
        name: &'static str,
        text: &'static str,
        primary: bool,
        on_click: impl Fn(&mut Root, &mut Context<Root>) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let token = |part: &str, state: &str| {
            onyx(&format!(
                "--control-overlay-{}-{part}-{state}",
                if primary { "primary" } else { "secondary" }
            ))
        };
        div()
            .id(id)
            .flex_none()
            .h(px(32.))
            .min_w(px(60.))
            .px(px(12.))
            .flex()
            .items_center()
            .justify_center()
            .gap(px(4.))
            .rounded(px(8.))
            .border_1()
            .border_color(token("border", "default"))
            .bg(token("background", "default"))
            .text_color(token("text", "default"))
            .cursor_pointer()
            .hover(|style| {
                style
                    .bg(token("background", "hover"))
                    .border_color(token("border", "hover"))
            })
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |this, _, _, cx| {
                on_click(this, cx);
                cx.notify();
            }))
            .child(icon(name, 16., token("icon", "default")))
            .child(
                div()
                    .text_size(px(14.))
                    .line_height(px(18.))
                    .font_weight(FontWeight(500.))
                    .whitespace_nowrap()
                    .child(text),
            )
            .into_any_element()
    }

    /// `to` of module 427830 while unlocked: the toolbar at the top right.
    pub(super) fn overlay_toolbar(&self, keybind: String, cx: &mut Context<Self>) -> AnyElement {
        let admin_warning = self.overlay_keybind_admin_warning();
        div()
            .absolute()
            .top(px(24.))
            .right(px(24.))
            .flex()
            .flex_col()
            .items_end()
            .gap(px(6.))
            .child(
                div()
                    .flex()
                    .items_start()
                    .justify_end()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex()
                            .gap(px(8.))
                            .child(self.overlay_small_button(
                                "overlay-widgets-browse-button",
                                "overlay_widgets",
                                dc_intl::tr("Widgets"),
                                self.overlay.widgets_panel,
                                |this, _| this.overlay.widgets_panel = !this.overlay.widgets_panel,
                                cx,
                            ))
                            .child(self.overlay_small_button(
                                "overlay-widgets-hide-all-button",
                                "overlay_eye_slash",
                                dc_intl::tr("Hide All"),
                                false,
                                |this, _| this.overlay_change_layout(|layout| layout.hide_all()),
                                cx,
                            ))
                            .child(self.overlay_small_button(
                                "overlay-widgets-reset-button",
                                "overlay_refresh",
                                dc_intl::tr("Reset Default Layout"),
                                false,
                                |this, _| {
                                    this.overlay_change_layout(|layout| {
                                        layout.reset(&mut super::overlay::new_widget_id);
                                        true
                                    })
                                },
                                cx,
                            )),
                    )
                    // Report opens the Report a Problem dialog (module 967055).
                    .child(self.overlay_round_button(
                        "overlay-report-button",
                        "overlay_flag",
                        None,
                        |this, cx| this.overlay_open_report(cx),
                        cx,
                    ))
                    .child(self.overlay_round_button(
                        "overlay-close-button",
                        "overlay_x_large",
                        (!admin_warning).then_some(keybind),
                        |this, cx| {
                            if !this.overlay.locked {
                                this.overlay_toggle_lock(cx);
                            }
                        },
                        cx,
                    )),
            )
            .children(self.overlay_keybind_admin_banner(true, true, cx))
            .into_any_element()
    }

    /// `e9`: unlocked with no widget drawn, the centred "No widgets on screen" and its Widgets button.
    pub(super) fn overlay_empty_state(&self, cx: &mut Context<Self>) -> AnyElement {
        div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(12.))
                    .child(icon("overlay_widgets", 32., onyx("--white")))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap(px(4.))
                            .child(
                                div()
                                    .text_size(px(20.))
                                    .line_height(px(24.))
                                    .font_weight(FontWeight(600.))
                                    .text_color(onyx("--text-strong"))
                                    .child(dc_intl::tr("No widgets on screen")),
                            )
                            .child(
                                div()
                                    .text_size(px(16.))
                                    .line_height(px(20.))
                                    .text_color(onyx("--text-muted"))
                                    .child(dc_intl::tr("Open Widgets to choose what shows up.")),
                            ),
                    )
                    .child(self.overlay_small_button(
                        "overlay-widgets-empty-browse",
                        "overlay_widgets",
                        dc_intl::tr("Widgets"),
                        true,
                        |this, _| this.overlay.widgets_panel = true,
                        cx,
                    )),
            )
            .into_any_element()
    }

    /// A 24 px round button of a widget's extras (`button_Ry5oWJ`), its 12 px icon; `active` gives the brand border
    /// and icon (a pinned widget's pin).
    fn overlay_extras_button(
        &self,
        id: String,
        name: &'static str,
        active: bool,
        label: String,
        on_click: impl Fn(&mut Root, &mut Context<Root>) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // Module 968898: each button carries its label as a tooltip (`c.m`), drawn in the overlay window.
        let button = div()
            .id(gpui::SharedString::from(id.clone()))
            .size(px(24.))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .border_1()
            .border_color(if active {
                onyx("--background-brand")
            } else {
                rgba(SHADE_BORDER)
            })
            .bg(rgba(SHADE))
            .cursor_pointer()
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |this, _, _, cx| {
                on_click(this, cx);
                cx.notify();
            }))
            .child(icon(
                name,
                12.,
                if active {
                    onyx("--background-brand")
                } else {
                    onyx("--interactive-text-active")
                },
            ));
        self.with_tip(
            format!("{id}-tip"),
            super::tooltip::Tip::body(
                super::tooltip::Body::Text(label.into()),
                super::tooltip::Side::Top,
            ),
            button,
            cx,
        )
        .into_any_element()
    }

    /// `J` of module 427830 inside `extras_yjvjn7`: the title, the widget's own buttons and Hide widget.
    fn overlay_extras(
        &self,
        widget: &Widget,
        title: &'static str,
        frame: &Frame,
        group: gpui::SharedString,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let operating = self
            .overlay
            .drag
            .as_ref()
            .is_some_and(|drag| drag.id == widget.id && drag.drag.started);
        let below = !(widget.anchor.bottom.is_some() && widget.anchor.top.is_none());
        let right = widget.anchor.right.is_some() && widget.anchor.left.is_none();
        let id = widget.id.clone();
        let pin_id = id.clone();
        let hide_id = id.clone();
        // `renderButtons`: the voice, notifications, video and Go Live widgets have Settings and the pin (Go Live also
        // "View all streams" between them, module 968898 `GQ`); quick actions and chat none.
        let menu = match widget.kind.as_str() {
            layout::VOICE => Some(dc_overlay::menus::Menu::Voice),
            layout::NOTIFICATIONS => Some(dc_overlay::menus::Menu::Notifications),
            layout::VIDEO => Some(dc_overlay::menus::Menu::Video),
            layout::GO_LIVE => Some(dc_overlay::menus::Menu::GoLive),
            _ => None,
        };
        let streams_id = id.clone();
        let show_all = widget.show_all_streams();
        let streams_button = (widget.kind == layout::GO_LIVE).then(|| {
            // `GQ`: the screen icon, brand-coloured while every stream is listed; its tooltip says what a click does.
            self.overlay_extras_button(
                format!("overlay-streams-{id}"),
                "overlay_screen",
                show_all,
                dc_intl::t(if show_all { "q2B3rh" } else { "JKGi6o" }).to_owned(),
                move |this, _| {
                    let id = streams_id.clone();
                    this.overlay_change_layout(|layout| {
                        layout.set_meta(&id, "showAllStreams", serde_json::Value::Bool(!show_all))
                    });
                },
                cx,
            )
        });
        let row = div()
            .flex()
            .flex_row()
            .gap(px(4.))
            .min_w(px(0.))
            .px(px(8.))
            .child(
                div()
                    .h(px(22.))
                    .px(px(8.))
                    .py(px(2.))
                    .flex()
                    .items_center()
                    .rounded(px(12.))
                    .border_1()
                    .border_color(rgba(SHADE_BORDER))
                    .bg(rgba(SHADE))
                    .text_size(px(12.))
                    .line_height(px(16.))
                    .font_weight(FontWeight(600.))
                    .text_color(onyx("--text-strong"))
                    .whitespace_nowrap()
                    .child(title),
            )
            // Settings opens the widget's menu at the pointer (modules 51444, 320490).
            .when_some(menu, |this, menu| {
                this.child(self.overlay_extras_button(
                    format!("overlay-settings-{id}"),
                    "overlay_settings",
                    false,
                    dc_intl::t("3D5yo/").to_owned(),
                    move |this, _| this.overlay_open_menu(menu),
                    cx,
                ))
                .children(streams_button)
                .child(self.overlay_extras_button(
                    format!("overlay-pin-{id}"),
                    "overlay_pin",
                    widget.pinned,
                    dc_intl::t(if widget.pinned { "cSu80j" } else { "cM8Vnm" }).to_owned(),
                    move |this, _| {
                        let id = pin_id.clone();
                        this.overlay_change_layout(|layout| layout.set_pinned(&id, None));
                    },
                    cx,
                ))
            })
            .child(self.overlay_extras_button(
                format!("overlay-hide-{id}"),
                "overlay_eye_slash",
                false,
                dc_intl::tr("Hide widget").to_owned(),
                move |this, _| {
                    let id = hide_id.clone();
                    this.overlay_change_layout(|layout| layout.set_hidden(&[id], true));
                },
                cx,
            ));
        div()
            .absolute()
            .left_0()
            .min_w(relative(1.))
            .max_w(relative(1.))
            .flex()
            .when(right, |this| this.justify_end())
            .when(below, |this| this.top(relative(1.)).pt(px(10.)))
            .when(!below, |this| this.bottom(relative(1.)).pb(px(10.)))
            // `.lockExtras .extras` (or the box hovered) at full opacity; while the widget is moved or resized they go.
            .opacity(if self.overlay.show_widgets && !operating {
                frame.unlocked
            } else {
                0.
            })
            .when(!self.overlay.show_widgets && !operating, |this| {
                this.group_hover(group, |style| style.opacity(1.))
            })
            .mt(px(if below { -frame.rise } else { frame.rise }))
            .child(row)
            .into_any_element()
    }

    /// The drag container of one widget (`eO` of module 427830 around `v` of module 129537).
    pub(super) fn overlay_widget_frame(
        &self,
        widget: &Widget,
        title: &'static str,
        content: AnyElement,
        frame: &Frame,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let dragging = self
            .overlay
            .drag
            .as_ref()
            .filter(|drag| drag.id == widget.id && drag.drag.started);
        let anchor = match dragging {
            Some(drag) => drag.drag.anchor,
            None => drag::with_defaults(layout::anchor_pixels(
                widget.anchor,
                frame.width,
                frame.height,
            )),
        };
        // `f`: the requested size is never under the minimum; a resize in progress draws its own size.
        let (fixed_w, fixed_h) =
            match dragging.filter(|drag| drag.drag.operation != Operation::Move) {
                Some(drag) => (Some(drag.drag.size.0), Some(drag.drag.size.1)),
                None => drag::requested_size(
                    widget.size.pixels(frame.width, frame.height),
                    widget.min_size,
                ),
            };
        // `hidden: !H`: shown while unlocked, or pinned (`isShownInGame` is the pin) while locked.
        let shown = widget.pinned || !frame.locked;
        let unlocked = !frame.locked;
        let id = widget.id.clone();
        let config = widget.config();
        let min_size = widget.min_size;
        let group = gpui::SharedString::from(format!("overlay-widget-group-{}", widget.id));
        // `.unlocked.lockExtras`, `.unlocked.operation` and `.unlocked:hover`: the box shows.
        let boxed = self.overlay.show_widgets || dragging.is_some();
        let handles = if unlocked {
            drag::handles(config.resize_x, config.resize_y)
        } else {
            Vec::new()
        };
        let element = div()
            .id(gpui::SharedString::from(format!(
                "overlay-widget-{}",
                widget.id
            )))
            .group(group.clone())
            .absolute()
            .when(dragging.is_some(), |this| this.occlude())
            .min_w(px(widget.min_size.0))
            .min_h(px(widget.min_size.1))
            .when_some(fixed_w, |this, width| {
                this.w(px(width.max(widget.min_size.0)))
            })
            .when_some(fixed_h, |this, height| {
                this.h(px(height.max(widget.min_size.1)))
            })
            .p(px(drag::PADDING))
            .border(px(drag::BORDER))
            .border_dashed()
            .rounded(px(drag::RADIUS))
            .border_color(gpui::transparent_black())
            .when(unlocked, |this| {
                let mut background = rgba(BOX);
                background.a *= frame.unlocked;
                let mut border = rgba(BOX_BORDER);
                border.a *= frame.unlocked;
                if boxed {
                    this.bg(background).border_color(border)
                } else {
                    this.hover(move |style| style.bg(background).border_color(border))
                }
            })
            .when(!shown, |this| this.invisible())
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    if this.overlay.locked || !config.drag_anywhere {
                        return;
                    }
                    this.overlay_drag_start(&id, min_size, event.position, Operation::Move);
                }),
            )
            .child(probe(&self.overlay.bounds, format!("widget-{}", widget.id)))
            .child(content)
            .children(
                handles
                    .into_iter()
                    .map(|handle| self.overlay_resize_handle(&widget.id, min_size, handle, cx)),
            )
            .when(unlocked, |this| {
                this.child(self.overlay_extras(widget, title, frame, group, cx))
            });
        placed(element, anchor).into_any_element()
    }

    /// One resize handle (`renderResizeHandles`): a press starts that resize, its cursor while hovered.
    fn overlay_resize_handle(
        &self,
        id: &str,
        min_size: (f32, f32),
        handle: drag::Handle,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let cursor = match handle.cursor {
            drag::Cursor::NorthSouth => gpui::CursorStyle::ResizeUpDown,
            drag::Cursor::EastWest => gpui::CursorStyle::ResizeLeftRight,
            drag::Cursor::NorthWestSouthEast => gpui::CursorStyle::ResizeUpLeftDownRight,
            drag::Cursor::NorthEastSouthWest => gpui::CursorStyle::ResizeUpRightDownLeft,
        };
        let widget = id.to_owned();
        let operation = handle.operation;
        let element = div()
            .id(gpui::SharedString::from(format!(
                "overlay-resize-{id}-{operation:?}"
            )))
            .absolute()
            .when_some(handle.width, |this, width| this.w(px(width)))
            .when_some(handle.height, |this, height| this.h(px(height)))
            .cursor(cursor)
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    if !this.overlay.locked {
                        this.overlay_drag_start(&widget, min_size, event.position, operation);
                    }
                }),
            );
        placed(element, handle.anchor).into_any_element()
    }
}

// ----- the drag -----

impl Root {
    /// The press on a widget (`handleMouseDown` with `dragAnywhere`, or a drag handle such as the Chat widget's
    /// header) or on a resize handle (`handleResizeMouseDown`): the operation starts once the pointer has gone 2 px.
    pub(super) fn overlay_drag_start(
        &mut self,
        id: &str,
        min_size: (f32, f32),
        position: gpui::Point<Pixels>,
        operation: Operation,
    ) {
        let Some(bounds) = self
            .overlay
            .bounds
            .borrow()
            .get(&format!("widget-{id}"))
            .copied()
        else {
            return;
        };
        let (width, height) = self.overlay.size;
        let container = Container::window(width, height);
        let layout = self.overlay_layout();
        let Some(widget) = layout.widgets().into_iter().find(|widget| widget.id == id) else {
            return;
        };
        let anchor = layout::anchor_pixels(widget.anchor, width, height);
        // The probe fills the padding box: the border is outside it.
        let size = (
            f32::from(bounds.size.width) + 2. * drag::BORDER,
            f32::from(bounds.size.height) + 2. * drag::BORDER,
        );
        let pointer = (f32::from(position.x), f32::from(position.y));
        self.overlay.drag = Some(super::overlay::WidgetDrag {
            id: id.to_owned(),
            drag: Drag::start(operation, pointer, anchor, size, container),
            min_size,
        });
    }

    /// The pointer moved over the window while a widget is held.
    pub(super) fn overlay_drag_move(&mut self, position: gpui::Point<Pixels>) -> bool {
        let (width, height) = self.overlay.size;
        let Some(held) = self.overlay.drag.as_mut() else {
            return false;
        };
        let min_size = held.min_size;
        held.drag.moved(
            (f32::from(position.x), f32::from(position.y)),
            Container::window(width, height),
            min_size,
        )
    }

    /// The button came up (`handleOperationEnd`, then `onUpdate` or `onClick`): a moved widget keeps its anchor as
    /// fractions of the window (`LAYOUT_UPDATE_WIDGET`); either way it comes to the top (`LAYOUT_SET_TOP_WIDGET`).
    pub(super) fn overlay_drag_end(&mut self) {
        let Some(held) = self.overlay.drag.take() else {
            return;
        };
        let (width, height) = self.overlay.size;
        let anchor = held
            .drag
            .end(Container::window(width, height), held.drag.size)
            .map(|anchor| drag::to_fractions(anchor, width, height));
        let id = held.id;
        let resized = held.drag.started && held.drag.operation != Operation::Move;
        let pixels = held.drag.size;
        self.overlay_change_layout(|layout| {
            // `onUpdate`: the anchor as fractions (`NO`) and a resized size as it is stored (`R9`: fractions unless
            // fixed, auto sides stay auto).
            let size = resized
                .then(|| layout.widgets().into_iter().find(|widget| widget.id == id))
                .flatten()
                .map(|widget| widget.size.stored(pixels, width, height));
            let moved = anchor.is_some_and(|anchor| layout.update_widget(&id, Some(anchor), size));
            layout.set_top(&id) || moved
        });
        if resized {
            tracing::debug!("overlay widget resized to {}x{}", pixels.0, pixels.1);
        }
    }
}

// ----- notifications -----

/// A toast as it was last drawn: kept for its leave animation once it is gone from the list.
#[derive(Clone, Debug)]
pub(super) struct DrawnToast {
    pub id: u64,
    pub toast: Toast,
    pub index: usize,
    pub top: f32,
    pub height: f32,
    pub locked: bool,
}

/// The toasts of the last frame that are not listed now start leaving (`leave` of `Ru`, module 57019); leaving ones
/// are kept for `LEAVE_MS`.
pub(super) fn update_leaving(
    drawn: &[DrawnToast],
    listed: &[u64],
    leaving: &mut Vec<(DrawnToast, f64)>,
    now: f64,
) {
    for gone in drawn.iter().filter(|toast| !listed.contains(&toast.id)) {
        if !leaving.iter().any(|(toast, _)| toast.id == gone.id) {
            leaving.push((gone.clone(), now));
        }
    }
    leaving.retain(|(toast, since)| now - since < notify::LEAVE_MS && !listed.contains(&toast.id));
}

/// One keycap (`key_22r1VZ keySpan_22r1VZ`): `--background-base-low`, a 1 px `--border-subtle` border, `--radius-xs`,
/// the code font at 10 px semibold in capitals, 16 px tall, 4 px inside and either side (none before the next key).
fn keycap(key: String, first: bool) -> AnyElement {
    div()
        .flex_none()
        .h(px(16.))
        .px(px(4.))
        .when(first, |this| this.ml(px(4.)))
        .mr(px(4.))
        .flex()
        .items_center()
        .rounded(px(4.))
        .border_1()
        .border_color(onyx("--border-subtle"))
        .bg(onyx("--background-base-low"))
        .text_color(onyx("--text-muted"))
        .font_family(super::MONO)
        .text_size(px(10.))
        .line_height(px(14.))
        .font_weight(FontWeight(600.))
        .child(key.to_uppercase())
        .into_any_element()
}

impl Root {
    /// One toast (`x` of module 376113): the 40 px icon 12 px before the details (title, body, hint, buttons), the
    /// dismiss button at the top right on hover.
    pub(super) fn overlay_toast(
        &self,
        id: u64,
        toast: &Toast,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let group = gpui::SharedString::from(format!("overlay-toast-{id}"));
        let clickable = toast.click.is_some();
        // `game:{id}`: the welcome nudge's game (`er` of module 348639). Its 40 px slot (`avatar_yoCgi_`) stays empty
        // while the application or its picture is unknown, as `er` renders nothing inside it.
        let game = toast
            .icon
            .as_deref()
            .and_then(|key| key.strip_prefix("game:"))
            .and_then(|id| self.overlay_welcome_icon(id, cx));
        let icon_box = toast.icon.as_ref().map(|key| {
            div()
                .flex_none()
                .size(px(40.))
                .mr(px(12.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(2.))
                .children(if let Some(name) = key.strip_prefix("icon:") {
                    Some(icon(name, 24., onyx("--text-default")).into_any_element())
                } else if let Some(image) = &game {
                    // Module 263577 `V` at size 40: at most 40 px wide and 40 px tall, contained, `--radius-xs`.
                    Some(
                        img(image.clone())
                            .max_w(px(40.))
                            .h(px(40.))
                            .object_fit(gpui::ObjectFit::Contain)
                            .rounded(px(4.))
                            .into_any_element(),
                    )
                } else {
                    self.images
                        .get(key)
                        .cloned()
                        .map(|image| img(image).size(px(40.)).rounded_full().into_any_element())
                })
        });
        let footer = toast
            .footer
            .as_ref()
            .and_then(|footer| self.overlay_toast_footer(id, footer, cx));
        let button = |label: String, confirm: bool, action: ToastAction| {
            let (background, border, text) = if confirm {
                (
                    "--control-connected-background-default",
                    "--control-connected-border-default",
                    "--control-connected-text-default",
                )
            } else {
                (
                    "--control-secondary-background-default",
                    "--control-secondary-border-default",
                    "--control-secondary-text-default",
                )
            };
            div()
                .id(gpui::SharedString::from(format!(
                    "overlay-toast-{id}-{confirm}"
                )))
                .max_w(relative(0.5))
                .h(px(32.))
                .min_w(px(60.))
                .px(px(12.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(8.))
                .border_1()
                .border_color(onyx(border))
                .bg(onyx(background))
                .text_color(onyx(text))
                .text_size(px(14.))
                .line_height(px(18.))
                .font_weight(FontWeight(500.))
                .cursor_pointer()
                .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.overlay_toast_action(id, action, cx);
                    cx.stop_propagation();
                }))
                .child(label)
        };
        let has_buttons = toast.confirm.is_some() || toast.cancel.is_some();
        // `G` of module 376113: hovered or focused (being replied to).
        let focused = self
            .overlay
            .notices
            .entries()
            .iter()
            .any(|entry| entry.id == id && entry.status == notify::Status::Focused);
        let expanded = self.overlay.toast_hovered == Some(id) || focused;
        let locked = self.overlay.locked;
        let hint = toast
            .hint
            .as_ref()
            .filter(|_| !toast.hint_locked_only || (locked && !expanded));
        div()
            .id(group.clone())
            .group(group.clone())
            .relative()
            .when(!toast.pill, |this| this.w_full())
            // `nowPlayingNotificationAnimationWrapper_LCQ2_0`: `--background-base-lowest`, fully rounded, at 90%.
            .when(toast.pill, |this| {
                this.rounded(px(300.))
                    .bg(onyx("--background-base-lowest"))
                    .opacity(0.9)
            })
            .when(!toast.pill, |this| this.rounded(px(8.)).bg(rgba(TOAST)))
            .border_1()
            .border_color(onyx("--border-subtle"))
            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                if *hovered {
                    this.overlay.toast_hovered = Some(id);
                } else if this.overlay.toast_hovered == Some(id) {
                    this.overlay.toast_hovered = None;
                }
                cx.notify();
            }))
            .when(clickable, |this| {
                this.cursor_pointer()
                    .hover(|style| style.bg(rgba(TOAST_HOVER)))
            })
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .when_some(toast.click, |this, action| {
                this.on_click(
                    cx.listener(move |this, _, _, cx| this.overlay_toast_action(id, action, cx)),
                )
            })
            .child(
                div()
                    .when(!toast.pill, |this| this.p(px(8.)))
                    // `nowPlayingNotificationContainer_LCQ2_0`: 8 by 12.
                    .when(toast.pill, |this| this.py(px(8.)).px(px(12.)))
                    .flex()
                    .flex_col()
                    .child(
                        div().flex().children(icon_box).child(
                            div()
                                .flex_1()
                                .min_w(px(0.))
                                .flex()
                                .flex_col()
                                .justify_center()
                                .overflow_hidden()
                                // `body-sm/semibold`, two lines.
                                .when_some(toast.title.as_ref(), |this, title| {
                                    this.child(self.overlay_rich(
                                        title,
                                        (14., 18., 600.),
                                        onyx("--interactive-text-default"),
                                        Some(2),
                                    ))
                                })
                                // `body-sm/normal`, `maxBodyLines` doubled while expanded.
                                .when_some(toast.body.as_ref(), |this, body| {
                                    this.child(
                                        self.overlay_rich(
                                            body,
                                            (14., 18., 400.),
                                            onyx("--interactive-text-default"),
                                            toast.max_lines.map(|lines| {
                                                if expanded { lines * 2 } else { lines }
                                            }),
                                        ),
                                    )
                                })
                                // `footnote/medium` in `hint_yoCgi_`.
                                .when_some(hint, |this, hint| {
                                    this.child(div().mt(px(4.)).child(self.overlay_rich(
                                        hint,
                                        (12., 16., 500.),
                                        onyx("--text-muted"),
                                        None,
                                    )))
                                })
                                .when(has_buttons, |this| {
                                    this.child(
                                        div()
                                            .mt(px(8.))
                                            .flex()
                                            .gap(px(8.))
                                            .when_some(toast.confirm.clone(), |this, label| {
                                                this.child(button(
                                                    label,
                                                    true,
                                                    ToastAction::Confirm,
                                                ))
                                            })
                                            .when_some(toast.cancel.clone(), |this, label| {
                                                this.child(button(
                                                    label,
                                                    false,
                                                    ToastAction::Cancel,
                                                ))
                                            }),
                                    )
                                }),
                        ),
                    )
                    // `footer_yoCgi_`: its clicks stay in it.
                    .children(footer.map(|footer| {
                        div()
                            .id(gpui::SharedString::from(format!(
                                "overlay-toast-{id}-footer"
                            )))
                            .flex()
                            .on_click(|_, _, cx| cx.stop_propagation())
                            .child(footer)
                    })),
            )
            // `DismissButton`: 8 px past the top right corner, shown while the toast is hovered.
            .child(
                div()
                    .id(gpui::SharedString::from(format!(
                        "overlay-toast-{id}-dismiss"
                    )))
                    .absolute()
                    .top(px(-8.))
                    .right(px(-8.))
                    .size(px(24.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(16.))
                    .border_1()
                    .border_color(onyx("--border-subtle"))
                    .bg(onyx("--background-base-low"))
                    .invisible()
                    .group_hover(group, |style| style.visible())
                    .hover(|style| style.bg(onyx("--background-surface-high")))
                    .cursor_pointer()
                    .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.overlay_toast_action(id, ToastAction::Dismiss, cx);
                        cx.stop_propagation();
                    }))
                    .child(icon(
                        "overlay_x_small",
                        16.,
                        onyx("--interactive-text-default"),
                    )),
            )
            .into_any_element()
    }

    /// A toast's text in its runs: one wrapping, clamped text with its bold runs when it has only words; a row of
    /// words, keycaps (`keybindHook`, module 22802 `b`) and the game's icon (`gameIcon`) otherwise.
    pub(super) fn overlay_rich(
        &self,
        rich: &Rich,
        (size, line, weight): (f32, f32, f32),
        tint: Rgba,
        lines: Option<usize>,
    ) -> AnyElement {
        let bold = |tag: &Option<Box<str>>| tag.as_deref() == Some("$b");
        if !rich.has_hook() {
            let mut text = String::new();
            let mut highlights = Vec::new();
            for (run, tag) in &rich.0 {
                let start = text.len();
                text.push_str(run);
                if bold(tag) {
                    highlights.push((
                        start..text.len(),
                        gpui::HighlightStyle {
                            font_weight: Some(FontWeight::BOLD),
                            ..gpui::HighlightStyle::default()
                        },
                    ));
                }
            }
            return div()
                .text_size(px(size))
                .line_height(px(line))
                .font_weight(FontWeight(weight))
                .text_color(tint)
                .when_some(lines, |this, lines| this.line_clamp(lines))
                .child(gpui::StyledText::new(text).with_highlights(highlights))
                .into_any_element();
        }
        let mut row = div()
            .flex()
            .flex_wrap()
            .items_center()
            .text_size(px(size))
            .line_height(px(line))
            .font_weight(FontWeight(weight))
            .text_color(tint)
            .when(lines == Some(1), |this| {
                this.flex_nowrap().overflow_hidden()
            });
        for (run, tag) in &rich.0 {
            match tag.as_deref() {
                // Adjacent inline-block keys with no space between them: no line break inside a keybind.
                Some("keybindHook") => {
                    row = row.child(
                        div().flex().flex_none().items_center().children(
                            keycaps(run)
                                .into_iter()
                                .enumerate()
                                .map(|(index, key)| keycap(key, index == 0)),
                        ),
                    );
                }
                Some("gameIcon") => {
                    let picture = run
                        .strip_prefix("game:")
                        .and_then(|game| self.overlay_game_icon(Some(game)));
                    // `gameIcon_LCQ2_0`: 2 px corners, 1 px up; `XSMALL` is 24 px.
                    row = row.children(picture.map(|picture| {
                        img(picture)
                            .size(px(24.))
                            .rounded(px(2.))
                            .mt(px(-1.))
                            .flex_none()
                    }));
                }
                other => {
                    // Spaces at the ends of a word run stay as gaps between the pieces.
                    let leading = run.starts_with(' ');
                    let trailing = run.ends_with(' ');
                    let word = run.trim();
                    if word.is_empty() {
                        row = row.child(div().w(px(size * 0.25)));
                        continue;
                    }
                    row = row.child(
                        div()
                            .flex_none()
                            .when(leading, |this| this.pl(px(size * 0.25)))
                            .when(trailing, |this| this.pr(px(size * 0.25)))
                            .when(other == Some("$b"), |this| {
                                this.font_weight(FontWeight::BOLD)
                                    .text_color(onyx("--interactive-text-active"))
                            })
                            .whitespace_nowrap()
                            .child(word.to_owned()),
                    );
                }
            }
        }
        row.into_any_element()
    }

    /// `td` with `tA` (module 907357): "Invite friends to play" and a row for each friend playing `gaming_id`, at most
    /// `max`. None when nobody is.
    pub(super) fn overlay_friends_playing(
        &self,
        gaming_id: &str,
        max: usize,
        header: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let mut friends: Vec<(dc_state::Id, serde_json::Value)> = self
            .stores
            .relationships
            .iter()
            .filter(|(_, kind)| **kind == super::friends::RELATIONSHIP_FRIEND)
            .filter_map(|(&user, _)| {
                let activity = self
                    .stores
                    .presence
                    .get(user, None)?
                    .activities
                    .iter()
                    .find(|activity| activity["application_id"].as_str() == Some(gaming_id))?
                    .clone();
                Some((user, activity))
            })
            .collect();
        if friends.is_empty() {
            return None;
        }
        // Newest first, as the entries are made from `timestamps.start`.
        friends.sort_by(|a, b| {
            let start = |activity: &serde_json::Value| {
                activity["timestamps"]["start"].as_f64().unwrap_or(0.)
            };
            start(&b.1).total_cmp(&start(&a.1))
        });
        friends.truncate(max);
        let own = self
            .stores
            .current_user
            .as_ref()
            .and_then(|me| self.stores.presence.get(me.id, None))
            .map(|presence| presence.activities.clone())
            .unwrap_or_default();
        let joinable = dc_overlay::nudge::joinable_activity(&own, Some(gaming_id)).cloned();
        let rows: Vec<AnyElement> = friends
            .into_iter()
            .enumerate()
            .filter_map(|(index, (user, activity))| {
                self.overlay_friend_row(index, user, &activity, joinable.as_ref(), cx)
            })
            .collect();
        Some(
            div()
                .flex()
                .flex_col()
                .w_full()
                // `contentInventoryHeader_DKsPd0`: `body-xs/medium` in `--text-default`, 8 px under it (not in the
                // activity widget, `hideHeader`).
                .when(header, |this| {
                    this.child(
                        div()
                            .pb(px(8.))
                            .text_size(px(12.))
                            .line_height(px(16.))
                            .font_weight(FontWeight(500.))
                            .text_color(onyx("--text-default"))
                            .child(dc_intl::t("y9eo7a")),
                    )
                })
                .children(rows)
                .into_any_element(),
        )
    }

    /// `tu` (module 907357): the avatar, the name (`body-md/medium`, `--text-strong`) with LIVE while streaming, and
    /// Ask to Join (their activity has the JOIN flag) and the invite button (Invite to Join with a joinable activity
    /// of this account's, else a message inviting them).
    fn overlay_friend_row(
        &self,
        index: usize,
        user: dc_state::Id,
        activity: &serde_json::Value,
        joinable: Option<&serde_json::Value>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let friend = self.stores.users.get(&user)?;
        let (key, _) = super::avatar_source(friend);
        let avatar = self.images.get(&key).cloned();
        let streaming = self
            .stores
            .presence
            .get(user, None)
            .is_some_and(|presence| {
                presence
                    .activities
                    .iter()
                    .any(|a| a["type"].as_u64() == Some(1))
            });
        let name = friend.display_name().to_owned();
        let ask = activity["flags"].as_u64().unwrap_or(0) & dc_overlay::nudge::FLAG_JOIN != 0;
        let invite_label = if joinable.is_some() {
            dc_intl::t("3fRySx")
        } else {
            dc_intl::t("XHxDIV")
        };
        let sent_at = self.overlay.activity_invite_sent.get(&user).copied();
        let now = self.overlay_now();
        let invite_icon = match sent_at {
            Some(at) if now - at >= 2000. => "overlay_chat",
            Some(_) => "select_check",
            None if joinable.is_some() => "new_group",
            None => "send_message",
        };
        let application = activity["application_id"]
            .as_str()
            .and_then(|id| id.parse::<dc_state::Id>().ok());
        let party = activity["party"]["id"].as_str().map(str::to_owned);
        let own_application = joinable
            .and_then(|own| own["application_id"].as_str())
            .and_then(|id| id.parse::<dc_state::Id>().ok());
        let own_party = joinable.and_then(|own| own["party"]["id"].as_str().map(str::to_owned));
        let game = activity["name"].as_str().unwrap_or_default().to_owned();
        let button = |id: String, label: &'static str, name: &'static str| {
            div()
                .id(gpui::SharedString::from(id))
                .flex_none()
                .size(px(32.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(8.))
                .border_1()
                .border_color(onyx("--control-secondary-border-default"))
                .bg(onyx("--control-secondary-background-default"))
                .hover(|style| style.bg(onyx("--control-secondary-background-hover")))
                .cursor_pointer()
                .aria_label(label)
                .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(icon(name, 16., onyx("--control-secondary-text-default")))
        };
        Some(
            div()
                .id(gpui::SharedString::from(format!(
                    "overlay-friend-{index}-{user}"
                )))
                .flex()
                .items_center()
                .justify_center()
                .when(index > 0, |this| this.mt(px(12.)))
                .child(
                    div()
                        .flex_none()
                        .size(px(32.))
                        .rounded_full()
                        .overflow_hidden()
                        .children(avatar.map(|avatar| img(avatar).size(px(32.)).rounded_full())),
                )
                .child(
                    div()
                        .flex_grow(1.)
                        .mx(px(12.))
                        .overflow_hidden()
                        .flex()
                        .items_center()
                        .child(
                            div()
                                .truncate()
                                .text_size(px(16.))
                                .line_height(px(20.))
                                .font_weight(FontWeight(500.))
                                .text_color(onyx("--text-strong"))
                                .child(name),
                        )
                        .when(streaming, |this| {
                            this.child(div().ml(px(8.)).child(super::voice_invite::live_pill()))
                        }),
                )
                .child(
                    div()
                        .flex()
                        .gap(px(8.))
                        .when(ask, |this| {
                            this.child(
                                button(
                                    format!("overlay-ask-join-{user}"),
                                    dc_intl::t("OKsSCR"),
                                    "stage_hand_raise",
                                )
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.send_activity_invite(
                                            user,
                                            None,
                                            5,
                                            application,
                                            party.clone(),
                                            cx,
                                        );
                                    },
                                )),
                            )
                        })
                        .child(
                            button(format!("overlay-invite-{user}"), invite_label, invite_icon)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    match this.overlay.activity_invite_sent.get(&user) {
                                        Some(at) if this.overlay_now() - at >= 2000. => {
                                            this.open_dm_with(user, cx);
                                        }
                                        Some(_) => {}
                                        None => {
                                            let at = this.overlay_now();
                                            this.overlay.activity_invite_sent.insert(user, at);
                                            if own_application.is_some() {
                                                this.send_activity_invite(
                                                    user,
                                                    None,
                                                    1,
                                                    own_application,
                                                    own_party.clone(),
                                                    cx,
                                                );
                                            } else {
                                                this.overlay_send_play_invite(user, &game, cx);
                                            }
                                        }
                                    }
                                    cx.notify();
                                })),
                        ),
                )
                .into_any_element(),
        )
    }

    /// What a toast draws under its details.
    fn overlay_toast_footer(
        &self,
        id: u64,
        footer: &Footer,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        match footer {
            // `container_Dc13fP`: a line above, 12 px either side of it, the list's rows (module 907357 `ru`).
            Footer::FriendsPlaying { gaming_id } => {
                let list = self.overlay_friends_playing(gaming_id, 5, true, cx)?;
                Some(
                    div()
                        .w_full()
                        .mt(px(12.))
                        .pt(px(12.))
                        .border_t_1()
                        .border_color(onyx("--background-mod-strong"))
                        .child(list)
                        .into_any_element(),
                )
            }
            // `container_PD9G0Y`: 12 px above, full width; `textArea_PD9G0Y`: `--background-base-low`, a 1 px
            // hsla(0, 0%, 100%, .08) line, 6 px corners. Only while its box is mounted (expanded and unlocked).
            Footer::Reply { .. } => {
                let (_, editor) = self.overlay.reply.as_ref().filter(|(at, _)| *at == id)?;
                Some(
                    div()
                        .w_full()
                        .pt(px(12.))
                        .child(
                            div()
                                .w_full()
                                .bg(onyx("--background-base-low"))
                                .border_1()
                                .border_color(gpui::hsla(0., 0., 1., 0.08))
                                .rounded(px(6.))
                                // No attach button (`sansAttachButton_2x8-Qn`: 15 px before the text), the text
                                // area's 10 px after it, its 22 px line in the 44 px text area height.
                                .pl(px(15.))
                                .pr(px(10.))
                                .py(px(11.))
                                .child(editor.clone()),
                        )
                        .into_any_element(),
                )
            }
        }
    }

    /// `rS` (module 415173): the listed toasts, stacked while locked (`Ru`, module 57019), each placed by its spring.
    /// The first one is a click zone (`W` of module 376113) unless the widget is unpinned and locked or the toast
    /// opts out.
    pub(super) fn overlay_notifications(
        &mut self,
        locked: bool,
        pinned: bool,
        show_empty: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let now = self.overlay_now();
        let disabled = self.overlay_notification_disabled(dc_overlay::store::TEXT_CHAT);
        let listed: Vec<(usize, u64, Toast)> = if disabled {
            Vec::new()
        } else {
            self.overlay
                .notices
                .visible(locked)
                .into_iter()
                .map(|(index, entry)| (index, entry.id, entry.content.clone()))
                .collect()
        };
        let heights: Vec<f32> = listed
            .iter()
            .map(|(_, id, _)| {
                self.overlay
                    .bounds
                    .borrow()
                    .get(&format!("toast-{id}"))
                    .map_or(0., |bounds| f32::from(bounds.size.height))
            })
            .collect();
        let tops = notify::tops(&heights);
        let first = heights.first().copied().unwrap_or(0.);
        let ids: Vec<u64> = listed.iter().map(|(_, id, _)| *id).collect();
        let previous = std::mem::take(&mut self.overlay.toasts_drawn);
        update_leaving(&previous, &ids, &mut self.overlay.leaving, now);
        self.overlay.toasts_drawn = listed
            .iter()
            .enumerate()
            .map(|(slot, (index, id, toast))| DrawnToast {
                id: *id,
                toast: toast.clone(),
                index: *index,
                top: tops[slot],
                height: heights[slot],
                locked,
            })
            .collect();
        let mut children = Vec::new();
        // The dismissed ones go: transparent, 80% and pushed down (drawn over the listed ones once reversed).
        let leaving = self.overlay.leaving.clone();
        for (gone, _) in &leaving {
            let rest = notify::leave_pose(gone.index, gone.locked, gone.top, gone.height);
            let pose = self.overlay_toast_pose(gone.id, rest, rest, now);
            self.overlay.animating = true;
            let scale = notify::drawn_scale(pose.scale);
            let width = 300.;
            let shrink_x = width * (1. - scale) / 2.;
            children.push(
                div()
                    .absolute()
                    .left(px(shrink_x))
                    .w(px(width - 2. * shrink_x))
                    .top(px(pose.offset + gone.height * (1. - scale)))
                    .opacity(pose.opacity)
                    .child(self.overlay_toast(gone.id, &gone.toast, cx))
                    .into_any_element(),
            );
        }
        for id in self
            .overlay
            .springs
            .keys()
            .filter(|(id, part)| {
                *part <= 4
                    && !ids.contains(id)
                    && !self.overlay.leaving.iter().any(|(gone, _)| gone.id == *id)
            })
            .copied()
            .collect::<Vec<_>>()
        {
            self.overlay.springs.remove(&id);
        }
        for (slot, (index, id, toast)) in listed.iter().enumerate() {
            let rest = notify::stack_pose(*index, locked, tops[slot], heights[slot], first);
            let start = notify::enter_pose(locked, heights[slot], first);
            let pose = self.overlay_toast_pose(*id, rest, start, now);
            let stacked = locked && *index != 0;
            let zone = *index == 0 && !toast.no_zone && !(!pinned && locked);
            let scale = notify::drawn_scale(pose.scale);
            // `transform-origin: 50% 100%`: the card shrinks towards its bottom middle.
            let width = 300.;
            let shrink_x = width * (1. - scale) / 2.;
            let full = if stacked { first } else { heights[slot] };
            let shrink_y = full * (1. - scale);
            let card = div()
                .absolute()
                .left(px(shrink_x))
                .w(px(width - 2. * shrink_x))
                .top(px(pose.offset + shrink_y))
                .opacity(pose.opacity)
                .when(stacked, |this| {
                    this.h(px((full * scale).max(0.))).overflow_hidden()
                })
                .child(
                    div()
                        .relative()
                        .opacity(if stacked { 0. } else { pose.content_opacity })
                        .child(self.overlay_toast(*id, toast, cx))
                        .child(probe(&self.overlay.bounds, format!("toast-{id}"))),
                )
                .when(stacked, |this| {
                    // The stacked ones show only their card.
                    this.child(
                        div()
                            .absolute()
                            .top_0()
                            .left_0()
                            .size_full()
                            .rounded(px(8.))
                            .border_1()
                            .border_color(onyx("--border-subtle"))
                            .bg(rgba(TOAST)),
                    )
                })
                .when(zone, |this| this.child(self.overlay_zone_probe()));
            children.push(card.into_any_element());
        }
        children.reverse();
        let empty = listed.is_empty() && show_empty && !locked;
        div()
            .relative()
            .min_w(px(300.))
            .min_h(px(100.))
            .flex()
            .flex_col()
            .gap(px(8.))
            .children(children)
            .when(empty, |this| {
                this.child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(icon("overlay_bell", 24., onyx("--white")).opacity(0.24)),
                )
            })
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_chrome_constants_are_the_stylesheets() {
        // `rgba(19,19,24,.9)`, `hsla(0,0%,100%,.08)`, `rgba(0,0,0,.16)`, `hsla(0,0%,100%,.16)`.
        assert_eq!(SHADE & 0xff, (0.9f32 * 255.).round() as u32);
        assert_eq!(SHADE_BORDER & 0xff, (0.08f32 * 255.).round() as u32);
        assert_eq!(BOX & 0xff, (0.16f32 * 255.).round() as u32);
        assert_eq!(BOX_BORDER & 0xff, (0.16f32 * 255.).round() as u32);
        assert_eq!(drag::RADIUS, 22.);
    }

    #[test]
    fn a_toast_gone_from_the_list_leaves_for_300_ms() {
        let toast = |id| DrawnToast {
            id,
            toast: Toast::default(),
            index: 0,
            top: 0.,
            height: 60.,
            locked: true,
        };
        let mut leaving = Vec::new();
        update_leaving(&[toast(1), toast(2)], &[2], &mut leaving, 1000.);
        assert_eq!(leaving.iter().map(|(t, _)| t.id).collect::<Vec<_>>(), [1]);
        // Still leaving a little later, not twice.
        update_leaving(&[toast(2)], &[2], &mut leaving, 1200.);
        assert_eq!(leaving.len(), 1);
        // Gone after 300 ms.
        update_leaving(&[toast(2)], &[2], &mut leaving, 1300.);
        assert!(leaving.is_empty());
        // A toast listed again stops leaving.
        update_leaving(&[toast(3)], &[], &mut leaving, 2000.);
        update_leaving(&[], &[3], &mut leaving, 2010.);
        assert!(leaving.is_empty());
    }
}
