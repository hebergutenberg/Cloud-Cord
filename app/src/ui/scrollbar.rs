//! Interactive scrollbars matching the official `auto_tqapBM`, `thin_tqapBM`, and `fade_tqapBM` styles.
//!
//! Every scrollbar supports dragging the thumb directly, clicking anywhere along its gutter track to jump and drag,
//! optional hover/drag auto-hide (`fade`), and clean cancellation of active wheel glides or programmatic scroll
//! springs. Updates notify only `window.current_view()` so dragging a scrollbar inside a cached view never redraws
//! unrelated regions.

use super::{color, smooth_scroll};
use gpui::{
    Bounds, DispatchPhase, Hitbox, HitboxBehavior, IntoElement, ListOffset, ListState, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, ScrollHandle, Styled, Window, canvas,
    fill, point, px, size,
};
use std::cell::RefCell;
use std::rc::Rc;

/// Visual geometry of a vertical scrollbar, read from `auto_tqapBM` / `thin_tqapBM`.
#[derive(Clone, Copy, Debug)]
pub(in crate::ui) struct Metrics {
    /// Width of the interactive gutter along the right edge (`16` auto, `8` thin).
    pub gutter: f32,
    /// Painted width of the thumb (`8` auto, `4` thin).
    pub thumb_width: f32,
    /// Horizontal gap between the thumb's right edge and the container's right edge (`4` auto, `2` thin).
    pub right_inset: f32,
    /// Vertical gap above and below the painted thumb inside its hit box (`4` auto, `2` thin, `0` gutter).
    pub end_inset: f32,
    /// Corner radius of the painted thumb (`4` auto, `2` thin).
    pub radius: f32,
    /// Minimum outer height of the thumb (`40` official, `36` compact pickers).
    pub min_thumb: f32,
    /// Palette token for the thumb color.
    pub token: &'static str,
}

/// Official `auto_tqapBM`: 16 px gutter, 8 px thumb inset 4 px on every side, min 40 px tall.
pub(in crate::ui) const AUTO: Metrics = Metrics {
    gutter: 16.,
    thumb_width: 8.,
    right_inset: 4.,
    end_inset: 4.,
    radius: 4.,
    min_thumb: 40.,
    token: "--scrollbar-auto-thumb",
};

/// Official `thin_tqapBM`: 8 px gutter, 4 px thumb inset 2 px on every side, min 40 px tall.
pub(in crate::ui) const THIN: Metrics = Metrics {
    gutter: 8.,
    thumb_width: 4.,
    right_inset: 2.,
    end_inset: 2.,
    radius: 2.,
    min_thumb: 40.,
    token: "--scrollbar-thin-thumb",
};

/// 8 px gutter with a 4 px `--scrollbar-auto-thumb` flush to top/bottom (`discover::gutter_scrollbar`).
pub(in crate::ui) const GUTTER: Metrics = Metrics {
    gutter: 8.,
    thumb_width: 4.,
    right_inset: 2.,
    end_inset: 0.,
    radius: 2.,
    min_thumb: 40.,
    token: "--scrollbar-auto-thumb",
};

/// Compact picker `thin_tqapBM`: 8 px gutter, 4 px thumb inset 2 px on every side, min 36 px painted.
pub(in crate::ui) const PICKER_THIN: Metrics = Metrics {
    gutter: 8.,
    thumb_width: 4.,
    right_inset: 2.,
    end_inset: 2.,
    radius: 2.,
    min_thumb: 40.,
    token: "--scrollbar-thin-thumb",
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct DragKey(u32, u32, u32, u32, u8);

fn drag_key(bounds: Bounds<Pixels>, axis: u8) -> DragKey {
    DragKey(
        f32::from(bounds.origin.x).round() as i32 as u32,
        f32::from(bounds.origin.y).round() as i32 as u32,
        f32::from(bounds.size.width).round() as i32 as u32,
        f32::from(bounds.size.height).round() as i32 as u32,
        axis,
    )
}

#[derive(Clone, Copy, Debug)]
struct ActiveDrag {
    key: DragKey,
    grab: f32,
}

thread_local! {
    static DRAG: RefCell<Option<ActiveDrag>> = const { RefCell::new(None) };
}

fn is_dragging(key: DragKey) -> bool {
    DRAG.with(|slot| slot.borrow().is_some_and(|drag| drag.key == key))
}

fn drag_grab(key: DragKey) -> Option<f32> {
    DRAG.with(|slot| {
        slot.borrow()
            .filter(|drag| drag.key == key)
            .map(|drag| drag.grab)
    })
}

fn start_drag(key: DragKey, grab: f32) {
    DRAG.with(|slot| *slot.borrow_mut() = Some(ActiveDrag { key, grab }));
}

fn end_drag(key: DragKey) -> bool {
    DRAG.with(|slot| {
        let mut slot = slot.borrow_mut();
        if slot.is_some_and(|drag| drag.key == key) {
            *slot = None;
            true
        } else {
            false
        }
    })
}

fn hovered(hitbox: &Hitbox, window: &Window) -> bool {
    hitbox.is_hovered(window)
        || (window.last_input_was_keyboard() && hitbox.bounds.contains(&window.mouse_position()))
}

/// Outer thumb `(start, length)` along an axis of length `viewport` with scroll range `0..=max`.
pub(in crate::ui) fn thumb_span(
    viewport: f32,
    max: f32,
    scrolled: f32,
    min_thumb: f32,
) -> Option<(f32, f32)> {
    if max <= 0.5 || viewport <= 1. {
        return None;
    }
    let length = (viewport * viewport / (viewport + max))
        .max(min_thumb)
        .min(viewport);
    let ratio = (scrolled / max).clamp(0., 1.);
    let start = (viewport - length) * ratio;
    Some((start, length))
}

/// Maps a dragged thumb's outer `desired_start` back to a scroll offset in `0..=max`.
pub(in crate::ui) fn drag_offset(
    viewport: f32,
    max: f32,
    desired_start: f32,
    min_thumb: f32,
) -> f32 {
    let Some((_, length)) = thumb_span(viewport, max, 0., min_thumb) else {
        return 0.;
    };
    let travel = viewport - length;
    if travel <= 0.5 {
        return 0.;
    }
    (desired_start / travel).clamp(0., 1.) * max
}

/// Maps a click at `local_pos` on the scrollbar track to a scroll offset centering the thumb on the pointer.
pub(in crate::ui) fn track_click_offset(
    viewport: f32,
    max: f32,
    local_pos: f32,
    min_thumb: f32,
) -> f32 {
    let Some((_, length)) = thumb_span(viewport, max, 0., min_thumb) else {
        return 0.;
    };
    drag_offset(viewport, max, local_pos - length / 2., min_thumb)
}

type DragHook = Rc<dyn Fn()>;

/// Draggable, track-clickable vertical scrollbar for any `ScrollHandle`.
pub(in crate::ui) fn vertical(
    handle: ScrollHandle,
    metrics: Metrics,
    fade: bool,
    on_drag_start: Option<DragHook>,
) -> impl IntoElement {
    let el = canvas(
        |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
        move |bounds, hitbox, window, _| {
            let key = drag_key(bounds, 0);
            let inside = hovered(&hitbox, window);
            let dragging = is_dragging(key);
            let viewport = f32::from(bounds.size.height);
            let max = f32::from(handle.max_offset().y);
            let scrolled = -f32::from(handle.offset().y);
            let span = thumb_span(viewport, max, scrolled, metrics.min_thumb);
            let current_view = window.current_view();

            // Left press inside the gutter: grab the thumb or jump the track and drag.
            {
                let handle = handle.clone();
                let hitbox = hitbox.clone();
                let on_drag_start = on_drag_start.clone();
                window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                    if phase != DispatchPhase::Bubble
                        || event.button != MouseButton::Left
                        || !hovered(&hitbox, window)
                    {
                        return;
                    }
                    let local_x = f32::from(event.position.x - bounds.left());
                    let local_y = f32::from(event.position.y - bounds.top());
                    let gutter_left = f32::from(bounds.size.width) - metrics.gutter;
                    if local_x < gutter_left || local_y < 0. || local_y > viewport {
                        return;
                    }
                    let Some((thumb_top, thumb_len)) = span else {
                        return;
                    };
                    smooth_scroll::cancel();
                    if let Some(hook) = &on_drag_start {
                        hook();
                    }
                    if local_y >= thumb_top && local_y <= thumb_top + thumb_len {
                        start_drag(key, local_y - thumb_top);
                    } else {
                        let target = track_click_offset(viewport, max, local_y, metrics.min_thumb);
                        handle.set_offset(point(handle.offset().x, px(-target)));
                        start_drag(key, thumb_len / 2.);
                    }
                    cx.stop_propagation();
                    cx.notify(current_view);
                });
            }

            // Mouse move: update scroll while dragging; if `fade`, refresh only on hover enter/leave.
            {
                let handle = handle.clone();
                let hitbox = hitbox.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                    if phase != DispatchPhase::Bubble {
                        return;
                    }
                    if let Some(grab) = drag_grab(key) {
                        if event.pressed_button == Some(MouseButton::Left) {
                            let local_y = f32::from(event.position.y - bounds.top());
                            let target =
                                drag_offset(viewport, max, local_y - grab, metrics.min_thumb);
                            handle.set_offset(point(handle.offset().x, px(-target)));
                        } else {
                            end_drag(key);
                        }
                        cx.stop_propagation();
                        cx.notify(current_view);
                    } else if fade && hovered(&hitbox, window) != inside {
                        cx.notify(current_view);
                    }
                });
            }

            // Mouse release: end drag cleanly.
            window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                if phase == DispatchPhase::Bubble
                    && event.button == MouseButton::Left
                    && end_drag(key)
                {
                    cx.notify(current_view);
                }
            });

            if fade && !inside && !dragging {
                return;
            }
            let Some((thumb_top, thumb_len)) = span else {
                return;
            };
            let paint_len = (thumb_len - 2. * metrics.end_inset).max(0.);
            if paint_len <= 0. {
                return;
            }
            let area = Bounds::new(
                point(
                    bounds.right() - px(metrics.right_inset + metrics.thumb_width),
                    bounds.top() + px(thumb_top + metrics.end_inset),
                ),
                size(px(metrics.thumb_width), px(paint_len)),
            );
            window.paint_quad(fill(area, color(metrics.token)).corner_radii(px(metrics.radius)));
        },
    )
    .absolute()
    .top_0();
    if fade {
        el.left_0().size_full()
    } else {
        el.right_0().w(px(metrics.gutter)).h_full()
    }
}

/// Always-visible draggable `auto_tqapBM` vertical scrollbar (`16 px` gutter, `8 px` thumb).
pub(in crate::ui) fn auto_vertical(handle: ScrollHandle) -> impl IntoElement {
    vertical(handle, AUTO, false, None)
}

/// Auto-hiding (`fade_tqapBM`) draggable `auto_tqapBM` vertical scrollbar.
pub(in crate::ui) fn auto_vertical_fade(handle: ScrollHandle) -> impl IntoElement {
    vertical(handle, AUTO, true, None)
}

/// Always-visible draggable `thin_tqapBM` vertical scrollbar (`8 px` gutter, `4 px` thumb).
pub(in crate::ui) fn thin_vertical(handle: ScrollHandle) -> impl IntoElement {
    vertical(handle, THIN, false, None)
}

/// Auto-hiding (`fade_tqapBM`) draggable `thin_tqapBM` vertical scrollbar.
pub(in crate::ui) fn thin_vertical_fade(handle: ScrollHandle) -> impl IntoElement {
    vertical(handle, THIN, true, None)
}

/// Always-visible draggable 8 px gutter scrollbar with `--scrollbar-auto-thumb` (`discover`, `shop`, `quests`, `boost`).
pub(in crate::ui) fn gutter_vertical(handle: ScrollHandle) -> impl IntoElement {
    vertical(handle, GUTTER, false, None)
}

/// Draggable, track-clickable horizontal `auto_tqapBM` scrollbar (`16 px` gutter along the bottom edge).
pub(in crate::ui) fn auto_horizontal(handle: ScrollHandle) -> impl IntoElement {
    canvas(
        |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
        move |bounds, hitbox, window, _| {
            let key = drag_key(bounds, 1);
            let viewport = f32::from(bounds.size.width);
            let max = f32::from(handle.max_offset().x);
            let scrolled = -f32::from(handle.offset().x);
            let span = thumb_span(viewport, max, scrolled, AUTO.min_thumb);
            let current_view = window.current_view();

            {
                let handle = handle.clone();
                let hitbox = hitbox.clone();
                window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                    if phase != DispatchPhase::Bubble
                        || event.button != MouseButton::Left
                        || !hovered(&hitbox, window)
                    {
                        return;
                    }
                    let local_x = f32::from(event.position.x - bounds.left());
                    let local_y = f32::from(event.position.y - bounds.top());
                    let gutter_top = f32::from(bounds.size.height) - AUTO.gutter;
                    if local_y < gutter_top || local_x < 0. || local_x > viewport {
                        return;
                    }
                    let Some((thumb_left, thumb_len)) = span else {
                        return;
                    };
                    smooth_scroll::cancel();
                    if local_x >= thumb_left && local_x <= thumb_left + thumb_len {
                        start_drag(key, local_x - thumb_left);
                    } else {
                        let target = track_click_offset(viewport, max, local_x, AUTO.min_thumb);
                        handle.set_offset(point(px(-target), handle.offset().y));
                        start_drag(key, thumb_len / 2.);
                    }
                    cx.stop_propagation();
                    cx.notify(current_view);
                });
            }

            {
                let handle = handle.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                    if phase != DispatchPhase::Bubble {
                        return;
                    }
                    if let Some(grab) = drag_grab(key) {
                        if event.pressed_button == Some(MouseButton::Left) {
                            let local_x = f32::from(event.position.x - bounds.left());
                            let target = drag_offset(viewport, max, local_x - grab, AUTO.min_thumb);
                            handle.set_offset(point(px(-target), handle.offset().y));
                        } else {
                            end_drag(key);
                        }
                        cx.stop_propagation();
                        cx.notify(current_view);
                    }
                });
            }

            window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                if phase == DispatchPhase::Bubble
                    && event.button == MouseButton::Left
                    && end_drag(key)
                {
                    cx.notify(current_view);
                }
            });

            let Some((thumb_left, thumb_len)) = span else {
                return;
            };
            let paint_len = (thumb_len - 2. * AUTO.end_inset).max(0.);
            if paint_len <= 0. {
                return;
            }
            let area = Bounds::new(
                point(
                    bounds.left() + px(thumb_left + AUTO.end_inset),
                    bounds.bottom() - px(AUTO.right_inset + AUTO.thumb_width),
                ),
                size(px(paint_len), px(AUTO.thumb_width)),
            );
            window.paint_quad(fill(area, color(AUTO.token)).corner_radii(px(AUTO.radius)));
        },
    )
    .absolute()
    .bottom_0()
    .left_0()
    .h(px(AUTO.gutter))
    .w_full()
}

fn apply_list_offset(list: &ListState, custom: Option<&Rc<dyn Fn(f32)>>, target: f32) {
    if let Some(custom) = custom {
        custom(target);
    } else if target <= 0.5 {
        list.scroll_to(ListOffset {
            item_ix: 0,
            offset_in_item: px(0.),
        });
    } else {
        list.set_offset_from_scrollbar(point(px(0.), px(-target)));
    }
}

/// Draggable, track-clickable vertical scrollbar backed by a virtualized `ListState`.
///
/// When `known_total` is `Some((total_height, scrolled_px))`, those exact metrics drive the thumb (used by pickers
/// whose row heights are known analytically); otherwise `ListState::max_offset_for_scrollbar` and
/// `scroll_px_offset_for_scrollbar` are used directly.
pub(in crate::ui) fn list_vertical(
    list: ListState,
    metrics: Metrics,
    fade: bool,
    known_total: Option<(f32, f32)>,
    scroll_to_px: Option<Rc<dyn Fn(f32)>>,
) -> impl IntoElement {
    let el = canvas(
        |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
        move |bounds, hitbox, window, _| {
            let key = drag_key(bounds, 2);
            let inside = hovered(&hitbox, window);
            let dragging = is_dragging(key);
            let viewport = f32::from(bounds.size.height);
            let (max, scrolled) = match known_total {
                Some((total, offset)) => ((total - viewport).max(0.), offset),
                None => (
                    f32::from(list.max_offset_for_scrollbar().y),
                    -f32::from(list.scroll_px_offset_for_scrollbar().y),
                ),
            };
            let span = thumb_span(viewport, max, scrolled, metrics.min_thumb);
            let current_view = window.current_view();

            {
                let list = list.clone();
                let hitbox = hitbox.clone();
                let scroll_to_px = scroll_to_px.clone();
                window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                    if phase != DispatchPhase::Bubble
                        || event.button != MouseButton::Left
                        || !hovered(&hitbox, window)
                    {
                        return;
                    }
                    let local_x = f32::from(event.position.x - bounds.left());
                    let local_y = f32::from(event.position.y - bounds.top());
                    let gutter_left = f32::from(bounds.size.width) - metrics.gutter;
                    if local_x < gutter_left || local_y < 0. || local_y > viewport {
                        return;
                    }
                    let Some((thumb_top, thumb_len)) = span else {
                        return;
                    };
                    smooth_scroll::cancel();
                    if local_y >= thumb_top && local_y <= thumb_top + thumb_len {
                        start_drag(key, local_y - thumb_top);
                        list.scrollbar_drag_started();
                    } else {
                        let target = track_click_offset(viewport, max, local_y, metrics.min_thumb);
                        list.scrollbar_drag_started();
                        apply_list_offset(&list, scroll_to_px.as_ref(), target);
                        start_drag(key, thumb_len / 2.);
                    }
                    cx.stop_propagation();
                    cx.notify(current_view);
                });
            }

            {
                let list = list.clone();
                let hitbox = hitbox.clone();
                let scroll_to_px = scroll_to_px.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                    if phase != DispatchPhase::Bubble {
                        return;
                    }
                    if let Some(grab) = drag_grab(key) {
                        if event.pressed_button == Some(MouseButton::Left) {
                            let local_y = f32::from(event.position.y - bounds.top());
                            let target =
                                drag_offset(viewport, max, local_y - grab, metrics.min_thumb);
                            apply_list_offset(&list, scroll_to_px.as_ref(), target);
                        } else {
                            end_drag(key);
                            list.scrollbar_drag_ended();
                        }
                        cx.stop_propagation();
                        cx.notify(current_view);
                    } else if fade && hovered(&hitbox, window) != inside {
                        cx.notify(current_view);
                    }
                });
            }

            {
                let list = list.clone();
                window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                    if phase == DispatchPhase::Bubble
                        && event.button == MouseButton::Left
                        && end_drag(key)
                    {
                        list.scrollbar_drag_ended();
                        cx.notify(current_view);
                    }
                });
            }

            if fade && !inside && !dragging {
                return;
            }
            let Some((thumb_top, thumb_len)) = span else {
                return;
            };
            let paint_len = (thumb_len - 2. * metrics.end_inset).max(0.);
            if paint_len <= 0. {
                return;
            }
            let area = Bounds::new(
                point(
                    bounds.right() - px(metrics.right_inset + metrics.thumb_width),
                    bounds.top() + px(thumb_top + metrics.end_inset),
                ),
                size(px(metrics.thumb_width), px(paint_len)),
            );
            window.paint_quad(fill(area, color(metrics.token)).corner_radii(px(metrics.radius)));
        },
    )
    .absolute()
    .top_0();
    if fade {
        el.left_0().size_full()
    } else {
        el.right_0().w(px(metrics.gutter)).h_full()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thumb_span_and_drag_offset_roundtrip_across_scroll_range() {
        let viewport = 600.;
        let max = 30_000.;
        let (top0, len0) = thumb_span(viewport, max, 0., AUTO.min_thumb).unwrap();
        assert_eq!(top0, 0.);
        assert_eq!(len0, 40.);
        let (top_end, _) = thumb_span(viewport, max, max, AUTO.min_thumb).unwrap();
        assert!((top_end - (viewport - 40.)).abs() < 0.01);

        let mid = drag_offset(viewport, max, (viewport - 40.) / 2., AUTO.min_thumb);
        assert!((mid - max / 2.).abs() < 0.5);
        assert_eq!(drag_offset(viewport, max, -100., AUTO.min_thumb), 0.);
        assert_eq!(drag_offset(viewport, max, 10_000., AUTO.min_thumb), max);
    }

    #[test]
    fn track_click_centers_thumb_on_pointer() {
        let viewport = 500.;
        let max = 1500.;
        // Clicking the middle of the track scrolls to the middle of the content.
        let mid = track_click_offset(viewport, max, viewport / 2., AUTO.min_thumb);
        assert!((mid - max / 2.).abs() < 0.5, "mid={mid}");
        // Clicking the very top clamps to 0; clicking the very bottom clamps to max.
        assert_eq!(track_click_offset(viewport, max, 0., AUTO.min_thumb), 0.);
        assert_eq!(
            track_click_offset(viewport, max, viewport, AUTO.min_thumb),
            max
        );
    }

    #[test]
    fn non_scrollable_content_has_no_thumb() {
        assert_eq!(thumb_span(600., 0., 0., AUTO.min_thumb), None);
        assert_eq!(thumb_span(600., 0.4, 0., THIN.min_thumb), None);
    }
}
