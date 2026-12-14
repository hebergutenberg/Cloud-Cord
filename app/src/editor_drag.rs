//! Mouse selection in a text field. A press starts a drag that follows the pointer anywhere in the window until the
//! button is let go, as a native field (and Blink's) does: the listeners are window-wide while the drag lasts, so a
//! pointer outside the field keeps extending the selection and a release outside ends it.
//!
//! Outside the text the pointer is clamped onto it: in the box's padding it reads as on the nearest row, above the box
//! it reaches the start of the text (or the first visible row, when rows are scrolled out above), under it the end (or
//! the last visible row), and beside it the nearest place on the pointer's row. While the pointer is held past an edge with rows hidden beyond it, the
//! selection keeps growing one row at a time and the scrolling box follows the caret (`ui::caret_follow`).

use super::{Editor, Laid, Line};
use gpui::{
    App, Bounds, Context, DispatchPhase, Entity, MouseButton, MouseMoveEvent, MouseUpEvent, Pixels,
    Point, Window, WrappedLineLayout, point, px,
};
use std::ops::Range;

/// What a drag extends by: characters after a single press, words after a double one, lines after a triple one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Unit {
    #[default]
    Char,
    Word,
    Line,
}

#[derive(Default)]
pub(super) struct Drag {
    active: bool,
    unit: Unit,
    /// The word or line pressed on, kept whole while the drag extends by words or lines.
    anchor: Range<usize>,
    /// The pointer's last position in the window.
    pointer: Option<Point<Pixels>>,
    /// Auto-scroll distance gathered towards the next row.
    carry: Pixels,
    ticking: bool,
    /// Whether the window has been seen active during the drag: only a change to inactive ends it.
    seen_active: bool,
}

impl Drag {
    pub(super) fn begin(&mut self, unit: Unit, anchor: Range<usize>) {
        self.active = true;
        self.unit = unit;
        self.anchor = anchor;
        self.pointer = None;
        self.carry = px(0.);
        self.seen_active = false;
    }

    /// Whether the drag has to end now: the window went inactive during it, or the field lost focus.
    fn lost(&mut self, window_active: bool, focused: bool) -> bool {
        if !self.active {
            return false;
        }
        if window_active {
            self.seen_active = true;
        }
        (self.seen_active && !window_active) || !focused
    }

    pub(super) fn end(&mut self) {
        self.active = false;
        self.pointer = None;
        self.carry = px(0.);
    }
}

/// Where a dragged pointer lands in the text.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Target {
    Start,
    End,
    /// A point from the text's top left, to be clamped onto the nearest row.
    At(Point<Pixels>),
}

/// The most a held pointer scrolls per tick, and the tick, as the chat's selection auto-scroll uses them.
const SCROLL_STEP_MAX: Pixels = px(24.);
const SCROLL_TICK_MS: u64 = 16;

/// The part of `text` the clip `view` shows; all of `text` when they do not meet.
pub(super) fn visible(text: Bounds<Pixels>, view: Bounds<Pixels>) -> Bounds<Pixels> {
    let shown = text.intersect(&view);
    if shown.size.height > px(0.) {
        shown
    } else {
        text
    }
}

fn hidden_above(text: Bounds<Pixels>, shown: Bounds<Pixels>) -> bool {
    text.top() < shown.top() - px(0.5)
}

fn hidden_below(text: Bounds<Pixels>, shown: Bounds<Pixels>) -> bool {
    text.bottom() > shown.bottom() + px(0.5)
}

/// The field's box around the visible text `shown`: the clip `view` it is painted in, at most one row past the text
/// above and below (a field with no clipping box of its own reads its row's height as its padding).
pub(super) fn field_box(
    shown: Bounds<Pixels>,
    view: Bounds<Pixels>,
    line_height: Pixels,
) -> Bounds<Pixels> {
    let top = view.top().max(shown.top() - line_height).min(shown.top());
    let bottom = view
        .bottom()
        .min(shown.bottom() + line_height)
        .max(shown.bottom());
    Bounds::new(
        point(shown.left(), top),
        gpui::size(shown.size.width, bottom - top),
    )
}

/// Where `pointer` (window coordinates) lands in a text laid out at `text`, of which `shown` is visible inside the
/// field's box `boxed`. Between the box's edge and the text (its padding) the pointer reads as on the nearest visible
/// row; past the box it reaches the start or end of the text, unless rows are scrolled out that way.
pub(super) fn target(
    pointer: Point<Pixels>,
    text: Bounds<Pixels>,
    shown: Bounds<Pixels>,
    boxed: Bounds<Pixels>,
) -> Target {
    let x = pointer.x - text.left();
    if pointer.y < shown.top() {
        if hidden_above(text, shown) || pointer.y >= boxed.top() {
            Target::At(point(x, shown.top() - text.top()))
        } else {
            Target::Start
        }
    } else if pointer.y >= shown.bottom() {
        if hidden_below(text, shown) || pointer.y < boxed.bottom() {
            Target::At(point(x, shown.bottom() - text.top() - px(1.)))
        } else {
            Target::End
        }
    } else {
        Target::At(point(x, pointer.y - text.top()))
    }
}

/// How far a pointer held past the visible text's top (negative) or bottom (positive) scrolls in one tick; zero inside,
/// or when no row is hidden that way.
pub(super) fn autoscroll_delta(
    pointer: Point<Pixels>,
    text: Bounds<Pixels>,
    shown: Bounds<Pixels>,
) -> Pixels {
    if pointer.y < shown.top() && hidden_above(text, shown) {
        -(shown.top() - pointer.y).min(SCROLL_STEP_MAX)
    } else if pointer.y >= shown.bottom() && hidden_below(text, shown) {
        (pointer.y - shown.bottom() + px(1.)).min(SCROLL_STEP_MAX)
    } else {
        px(0.)
    }
}

/// Whether a shaped run reads right to left (gpui's own test: the flag, or indices that fall along the run).
fn run_is_rtl(run: &gpui::ShapedRun) -> bool {
    run.rtl
        || matches!(
            (run.glyphs.first(), run.glyphs.last()),
            (Some(first), Some(last)) if first.index > last.index
        )
}

/// The glyphs of row `row` of a wrapped paragraph, each with its run's direction, and the row's x span in the
/// unwrapped line.
fn row_glyphs(
    layout: &WrappedLineLayout,
    row: usize,
) -> (Vec<(bool, &gpui::ShapedGlyph)>, Pixels, Pixels) {
    let line = &layout.unwrapped_layout;
    let flat: Vec<(bool, &gpui::ShapedGlyph)> = line
        .runs
        .iter()
        .flat_map(|run| {
            let rtl = run_is_rtl(run);
            run.glyphs.iter().map(move |glyph| (rtl, glyph))
        })
        .collect();
    let at = |boundary: &gpui::WrapBoundary| {
        let before: usize = line.runs[..boundary.run_ix.min(line.runs.len())]
            .iter()
            .map(|run| run.glyphs.len())
            .sum();
        (before + boundary.glyph_ix).min(flat.len())
    };
    let x_of = |index: usize| {
        flat.get(index)
            .map_or(line.width, |(_, glyph)| glyph.position.x)
    };
    let start = row
        .checked_sub(1)
        .and_then(|before| layout.wrap_boundaries.get(before))
        .map_or(0, at);
    let end = layout.wrap_boundaries.get(row).map_or(flat.len(), at);
    let left = if start == 0 { px(0.) } else { x_of(start) };
    let right = x_of(end);
    (flat[start..end.max(start)].to_vec(), left, right)
}

/// Where the next character after the one at `index` starts, or the paragraph's end.
fn next_start(layout: &WrappedLineLayout, index: usize) -> usize {
    let line = &layout.unwrapped_layout;
    line.runs
        .iter()
        .flat_map(|run| run.glyphs.iter())
        .map(|glyph| glyph.index)
        .filter(|start| *start > index)
        .min()
        .unwrap_or(line.len)
}

/// The offset at the left or right edge of a row, in the direction of the glyph drawn there: the left edge of a
/// right-to-left row is its end, its right edge its start.
fn row_edge(
    glyphs: &[(bool, &gpui::ShapedGlyph)],
    layout: &WrappedLineLayout,
    left: bool,
) -> Option<usize> {
    let by_x = |a: &&(bool, &gpui::ShapedGlyph), b: &&(bool, &gpui::ShapedGlyph)| {
        a.1.position
            .x
            .partial_cmp(&b.1.position.x)
            .unwrap_or(std::cmp::Ordering::Equal)
    };
    let (rtl, glyph) = if left {
        glyphs.iter().min_by(by_x)?
    } else {
        glyphs.iter().max_by(by_x)?
    };
    // The left edge of a right-to-left glyph, and the right edge of a left-to-right one, is where it ends.
    Some(if *rtl == left {
        next_start(layout, glyph.index)
    } else {
        glyph.index
    })
}

/// The offset nearest to `at` (from the paragraph's top left) in a plain paragraph, with `at` clamped onto the
/// nearest row and, beside the row, onto the row's nearest edge.
pub(super) fn closest_plain(
    layout: &WrappedLineLayout,
    at: Point<Pixels>,
    line_height: Pixels,
) -> usize {
    let rows = layout.wrap_boundaries.len() + 1;
    let row = (f32::from(at.y) / f32::from(line_height))
        .floor()
        .clamp(0., (rows - 1) as f32) as usize;
    let (glyphs, left, right) = row_glyphs(layout, row);
    let width = (right - left).max(px(0.));
    if (at.x < px(0.) || at.x >= width)
        && let Some(edge) = row_edge(&glyphs, layout, at.x < px(0.))
    {
        return edge;
    }
    layout
        .closest_index_for_position(
            point(at.x.clamp(px(0.), width), line_height * row as f32),
            line_height,
        )
        .unwrap_or_else(|nearest| nearest)
}

/// The selection a word or line drag makes: the unit pressed on stays whole and grows to the unit under the pointer,
/// as `(anchor, head)`.
pub(super) fn extend_by_unit(
    anchor: Range<usize>,
    at: usize,
    under: Range<usize>,
) -> (usize, usize) {
    if at < anchor.start {
        (anchor.end, under.start.min(anchor.start))
    } else if at > anchor.end {
        (anchor.start, under.end.max(anchor.end))
    } else {
        (anchor.start, anchor.end)
    }
}

impl Laid {
    fn text_height(&self) -> Pixels {
        self.lines
            .iter()
            .map(|(line, _)| line.height(self.line_height()))
            .fold(px(0.), |sum, height| sum + height)
    }

    /// The offset nearest to `at` (from the text's top left), with `at` clamped onto the text.
    fn index_clamped(&self, mut at: Point<Pixels>) -> usize {
        at.y =
            at.y.clamp(px(0.), (self.text_height() - px(1.)).max(px(0.)));
        let tops = self.paragraph_tops();
        let index = tops.iter().rposition(|top| at.y >= *top).unwrap_or(0);
        let Some((line, start)) = self.lines.get(index) else {
            return 0;
        };
        let local = point(at.x, at.y - tops[index]);
        let found = match line {
            Line::Plain(wrapped, _) => closest_plain(wrapped, local, self.line_height()),
            Line::Rich(_) => line.closest(local, self.line_height()),
        };
        self.real_offset(self.shown_offset(*start) + found)
    }

    fn shown(&self) -> Option<(Bounds<Pixels>, Bounds<Pixels>)> {
        let text = self.bounds?;
        Some((text, visible(text, self.view.unwrap_or(text))))
    }

    /// The offset a drag reaches with the pointer at `pointer` (window coordinates); `len` is the text's length.
    fn drag_index(&self, pointer: Point<Pixels>, len: usize) -> Option<usize> {
        let (text, shown) = self.shown()?;
        let boxed = field_box(shown, self.view.unwrap_or(text), self.line_height());
        Some(match target(pointer, text, shown, boxed) {
            Target::Start => 0,
            Target::End => len,
            Target::At(at) => self.index_clamped(at),
        })
    }

    /// The offset on the first row hidden past the edge the pointer is held beyond.
    fn scroll_index(&self, pointer: Point<Pixels>, down: bool) -> Option<usize> {
        let (text, shown) = self.shown()?;
        let y = if down {
            shown.bottom() - text.top()
        } else {
            shown.top() - text.top() - px(1.)
        };
        Some(self.index_clamped(point(pointer.x - text.left(), y)))
    }
}

impl Editor {
    /// Moves the drag's head to `at`, by whole words or lines when the drag started with a double or triple press.
    fn extend_drag(&mut self, at: usize) {
        let unit = self.drag.unit;
        if unit == Unit::Char {
            self.buffer.select_to(at);
            return;
        }
        if self.buffer.text().is_empty() {
            return;
        }
        match unit {
            Unit::Word => self.buffer.select_word_at(at),
            _ => self.buffer.select_line_at(at),
        }
        let under = self.buffer.selection();
        let (anchor, head) = extend_by_unit(self.drag.anchor.clone(), at, under);
        self.buffer.set_caret(anchor);
        self.buffer.select_to(head);
    }

    fn drag_to(&mut self, pointer: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        self.drag.pointer = Some(pointer);
        let len = self.buffer.text().len();
        let (at, scrolls) = {
            let laid = self.laid.borrow();
            let scrolls = laid
                .shown()
                .is_some_and(|(text, shown)| autoscroll_delta(pointer, text, shown) != px(0.));
            (laid.drag_index(pointer, len), scrolls)
        };
        if let Some(at) = at {
            self.extend_drag(at);
            self.settle();
            cx.notify();
        }
        if scrolls && !self.drag.ticking {
            self.drag.ticking = true;
            self.drag.carry = px(0.);
            cx.spawn_in(window, async move |this, cx| {
                loop {
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(SCROLL_TICK_MS))
                        .await;
                    let going = this
                        .update_in(cx, |editor, window, cx| editor.autoscroll_tick(window, cx))
                        .unwrap_or(false);
                    if !going {
                        break;
                    }
                }
            })
            .detach();
        }
    }

    /// One auto-scroll tick while the pointer is held past an edge; false once the drag or the hold is over.
    fn autoscroll_tick(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self
            .drag
            .lost(window.is_window_active(), self.focus.is_focused(window))
        {
            self.drag.end();
        }
        let delta = match (self.drag.active, self.drag.pointer) {
            (true, Some(pointer)) => self.laid.borrow().shown().map_or(px(0.), |(text, shown)| {
                autoscroll_delta(pointer, text, shown)
            }),
            _ => px(0.),
        };
        if delta == px(0.) {
            self.drag.ticking = false;
            self.drag.carry = px(0.);
            return false;
        }
        let line_height = self.laid.borrow().line_height();
        self.drag.carry += delta.abs();
        if self.drag.carry >= line_height {
            self.drag.carry -= line_height;
            let pointer = self.drag.pointer.unwrap_or_default();
            let at = self.laid.borrow().scroll_index(pointer, delta > px(0.));
            if let Some(at) = at {
                self.extend_drag(at);
                self.settle();
                cx.notify();
            }
        }
        true
    }
}

/// The window-wide listeners of a field, painted every frame and acting only while a drag it started is on. Mouse-up
/// ends the drag in the capture phase, so a handler above that stops the event cannot leave the drag stuck; a move with
/// the left button no longer down (released while the window had no capture), a blurred window or a field that lost
/// focus end it too.
pub(super) fn paint_listeners(editor: &Entity<Editor>, window: &mut Window, cx: &mut App) {
    if editor.read(cx).drag.active {
        let active = window.is_window_active();
        editor.update(cx, |editor, _| {
            if editor.drag.lost(active, editor.focus.is_focused(window)) {
                editor.drag.end();
            }
        });
    }
    window.on_mouse_event({
        let editor = editor.clone();
        move |event: &MouseMoveEvent, phase, window, cx| {
            if phase != DispatchPhase::Capture || !editor.read(cx).drag.active {
                return;
            }
            editor.update(cx, |editor, cx| {
                if event.pressed_button != Some(MouseButton::Left)
                    || !editor.focus.is_focused(window)
                {
                    editor.drag.end();
                    return;
                }
                editor.drag_to(event.position, window, cx);
            });
        }
    });
    window.on_mouse_event({
        let editor = editor.clone();
        move |event: &MouseUpEvent, phase, _, cx| {
            if phase != DispatchPhase::Capture
                || event.button != MouseButton::Left
                || !editor.read(cx).drag.active
            {
                return;
            }
            editor.update(cx, |editor, _| editor.drag.end());
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{FontId, GlyphId, LineLayout, ShapedGlyph, ShapedRun, WrapBoundary, size};
    use std::sync::Arc;

    fn bounds(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(x), px(y)), size(px(w), px(h)))
    }

    /// A paragraph of `count` two-byte characters, 10px each, on rows of `per_row` characters. Right to left puts
    /// the first character of each row on the right.
    fn paragraph(count: usize, per_row: usize, rtl: bool) -> WrappedLineLayout {
        let glyphs: Vec<ShapedGlyph> = (0..count)
            .map(|visual| {
                let logical = if rtl {
                    let row = visual / per_row;
                    let in_row = visual % per_row;
                    let row_len = per_row.min(count - row * per_row);
                    row * per_row + (row_len - 1 - in_row)
                } else {
                    visual
                };
                ShapedGlyph {
                    id: GlyphId(1),
                    position: point(px(10. * visual as f32), px(0.)),
                    index: logical * 2,
                    is_emoji: false,
                }
            })
            .collect();
        let wrap_boundaries = (1..count.div_ceil(per_row))
            .map(|row| WrapBoundary {
                run_ix: 0,
                glyph_ix: row * per_row,
            })
            .collect();
        WrappedLineLayout {
            unwrapped_layout: Arc::new(LineLayout {
                font_size: px(16.),
                width: px(10. * count as f32),
                ascent: px(12.),
                descent: px(4.),
                runs: vec![ShapedRun {
                    font_id: FontId(0),
                    glyphs,
                    rtl,
                }],
                len: count * 2,
            }),
            wrap_boundaries,
            wrap_width: None,
        }
    }

    #[test]
    fn pointer_outside_a_ltr_row_clamps_to_its_nearest_edge() {
        let line = paragraph(5, 5, false);
        let lh = px(22.);
        assert_eq!(closest_plain(&line, point(px(-80.), px(5.)), lh), 0);
        assert_eq!(closest_plain(&line, point(px(400.), px(5.)), lh), 10);
        assert_eq!(closest_plain(&line, point(px(21.), px(5.)), lh), 4);
        // Above and below the paragraph read as its first and last row.
        assert_eq!(closest_plain(&line, point(px(400.), px(-50.)), lh), 10);
        assert_eq!(closest_plain(&line, point(px(-5.), px(300.)), lh), 0);
    }

    #[test]
    fn pointer_outside_a_rtl_row_clamps_to_its_nearest_edge() {
        let line = paragraph(5, 5, true);
        let lh = px(22.);
        // Left of a right-to-left row is its end, right of it its start.
        assert_eq!(closest_plain(&line, point(px(-80.), px(5.)), lh), 10);
        assert_eq!(closest_plain(&line, point(px(400.), px(5.)), lh), 0);
        assert_eq!(closest_plain(&line, point(px(49.), px(5.)), lh), 0);
        assert_eq!(closest_plain(&line, point(px(1.), px(5.)), lh), 10);
    }

    #[test]
    fn pointer_outside_a_wrapped_paragraph_stays_on_its_row() {
        let lh = px(22.);
        let ltr = paragraph(10, 4, false);
        // Rows: 0..8, 8..16, 16..20 (bytes).
        assert_eq!(closest_plain(&ltr, point(px(-30.), px(30.)), lh), 8);
        assert_eq!(closest_plain(&ltr, point(px(300.), px(30.)), lh), 16);
        assert_eq!(closest_plain(&ltr, point(px(300.), px(50.)), lh), 20);
        assert_eq!(closest_plain(&ltr, point(px(-30.), px(400.)), lh), 16);
        let rtl = paragraph(10, 4, true);
        assert_eq!(closest_plain(&rtl, point(px(300.), px(30.)), lh), 8);
        assert_eq!(closest_plain(&rtl, point(px(-30.), px(30.)), lh), 16);
        assert_eq!(closest_plain(&rtl, point(px(-30.), px(5.)), lh), 8);
        assert_eq!(closest_plain(&rtl, point(px(300.), px(5.)), lh), 0);
    }

    #[test]
    fn targets_outside_the_visible_text() {
        let text = bounds(100., 100., 200., 66.);
        // A box with 17px of padding above and under the text, as the composer's.
        let boxed = field_box(text, bounds(80., 83., 240., 100.), px(22.));
        assert_eq!(boxed, bounds(100., 83., 200., 100.));
        // Nothing scrolled out: past the box above is the start, under it the end, beside is the pointer's row.
        assert_eq!(
            target(point(px(150.), px(20.)), text, text, boxed),
            Target::Start
        );
        assert_eq!(
            target(point(px(150.), px(500.)), text, text, boxed),
            Target::End
        );
        assert_eq!(
            target(point(px(10.), px(130.)), text, text, boxed),
            Target::At(point(px(-90.), px(30.)))
        );
        assert_eq!(
            target(point(px(900.), px(165.)), text, text, boxed),
            Target::At(point(px(800.), px(65.)))
        );
        // In the padding: the first or last row, at the pointer's x.
        assert_eq!(
            target(point(px(150.), px(90.)), text, text, boxed),
            Target::At(point(px(50.), px(0.)))
        );
        assert_eq!(
            target(point(px(150.), px(175.)), text, text, boxed),
            Target::At(point(px(50.), px(65.)))
        );
        // No clipping box of its own: one row of room above and under.
        let open = field_box(text, bounds(0., 0., 2000., 2000.), px(22.));
        assert_eq!(open, bounds(100., 78., 200., 110.));
        assert_eq!(
            target(point(px(150.), px(77.)), text, text, open),
            Target::Start
        );
        assert_eq!(
            target(point(px(150.), px(79.)), text, text, open),
            Target::At(point(px(50.), px(0.)))
        );
        // Rows hidden above and below a 22px window onto the middle row: the edge rows that show.
        let shown = visible(text, bounds(0., 122., 1000., 22.));
        assert_eq!(shown, bounds(100., 122., 200., 22.));
        assert_eq!(
            target(point(px(150.), px(20.)), text, shown, shown),
            Target::At(point(px(50.), px(22.)))
        );
        assert_eq!(
            target(point(px(150.), px(500.)), text, shown, shown),
            Target::At(point(px(50.), px(43.)))
        );
        // A clip that misses the text leaves the whole text.
        assert_eq!(visible(text, bounds(0., 0., 10., 10.)), text);
    }

    #[test]
    fn autoscroll_only_past_an_edge_with_rows_beyond() {
        let text = bounds(0., 0., 200., 110.);
        let shown = bounds(0., 22., 200., 44.);
        assert_eq!(
            autoscroll_delta(point(px(5.), px(40.)), text, shown),
            px(0.)
        );
        assert_eq!(
            autoscroll_delta(point(px(5.), px(12.)), text, shown),
            px(-10.)
        );
        assert_eq!(
            autoscroll_delta(point(px(5.), px(-300.)), text, shown),
            px(-24.)
        );
        assert_eq!(
            autoscroll_delta(point(px(5.), px(70.)), text, shown),
            px(5.)
        );
        assert_eq!(
            autoscroll_delta(point(px(5.), px(900.)), text, shown),
            px(24.)
        );
        // Scrolled to the top: nothing above to bring in.
        let top = bounds(0., 0., 200., 44.);
        assert_eq!(autoscroll_delta(point(px(5.), px(-30.)), text, top), px(0.));
        assert!(autoscroll_delta(point(px(5.), px(60.)), text, top) > px(0.));
        // Everything shown: no auto-scroll either way.
        assert_eq!(
            autoscroll_delta(point(px(5.), px(-30.)), text, text),
            px(0.)
        );
        assert_eq!(
            autoscroll_delta(point(px(5.), px(300.)), text, text),
            px(0.)
        );
    }

    #[test]
    fn only_a_window_going_inactive_during_the_drag_ends_it() {
        let mut drag = Drag::default();
        drag.begin(Unit::Char, 0..0);
        // Pressed in a window that is not active (a non-activating one): the drag goes on.
        assert!(!drag.lost(false, true));
        assert!(!drag.lost(true, true));
        // Active, then blurred: it ends.
        assert!(drag.lost(false, true));
        drag.begin(Unit::Char, 0..0);
        assert!(drag.lost(true, false));
        drag.end();
        assert!(!drag.lost(false, false));
    }

    #[test]
    fn word_and_line_drags_keep_the_pressed_unit() {
        // "hello big world": the word pressed on is 6..10 ("big ").
        assert_eq!(extend_by_unit(6..10, 8, 6..10), (6, 10));
        assert_eq!(extend_by_unit(6..10, 13, 10..15), (6, 15));
        assert_eq!(extend_by_unit(6..10, 2, 0..6), (10, 0));
        // A line drag: line 4..8 pressed, pointer on the first line.
        assert_eq!(extend_by_unit(4..8, 1, 0..3), (8, 0));
    }
}

/// The listeners themselves, through gpui's test window (built with the `capture` feature).
#[cfg(all(test, feature = "capture"))]
mod dispatch_tests {
    use super::*;
    use gpui::AppContext;

    fn style() -> super::super::EditorStyle {
        super::super::EditorStyle {
            font: gpui::font("Arial"),
            size: 16.,
            line_height: 22.,
            text: gpui::white().into(),
            placeholder: gpui::white().into(),
            placeholder_italic: false,
            selection: gpui::black().into(),
            caret: gpui::white().into(),
        }
    }

    struct Host(Entity<Editor>);

    impl gpui::Render for Host {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl gpui::IntoElement {
            use gpui::{InteractiveElement, ParentElement, Styled};
            // A clipping box whose padding above and under the text belongs to the field, as the composer's.
            gpui::div().size_full().p(px(60.)).child(
                gpui::div()
                    .w(px(300.))
                    .py(px(17.))
                    .overflow_hidden()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|host, event: &gpui::MouseDownEvent, window, cx| {
                            host.0
                                .update(cx, |editor, cx| editor.on_mouse_down(event, window, cx));
                        }),
                    )
                    .child(self.0.clone()),
            )
        }
    }

    fn host<'a>(
        cx: &'a mut gpui::TestAppContext,
        text: &str,
    ) -> (
        Entity<Editor>,
        Bounds<Pixels>,
        &'a mut gpui::VisualTestContext,
    ) {
        let text = text.to_owned();
        let (host, cx) = cx.add_window_view(|_, cx| {
            Host(cx.new(|cx| {
                let mut editor = Editor::new(style(), cx);
                editor.set_text(&text);
                editor
            }))
        });
        cx.run_until_parked();
        let editor = host.read_with(cx, |host, _| host.0.clone());
        cx.update(|window, _| {
            window.activate_window();
            window.refresh();
        });
        cx.run_until_parked();
        let bounds = editor.read_with(cx, |editor, _| {
            editor.laid.borrow().bounds.expect("painted")
        });
        (editor, bounds, cx)
    }

    fn selection(
        editor: &Entity<Editor>,
        cx: &mut gpui::VisualTestContext,
    ) -> (Range<usize>, bool) {
        editor.read_with(cx, |editor, _| {
            (editor.buffer.selection(), editor.drag.active)
        })
    }

    fn press(cx: &mut gpui::VisualTestContext, at: Point<Pixels>, clicks: usize) {
        cx.simulate_event(gpui::MouseDownEvent {
            position: at,
            modifiers: gpui::Modifiers::default(),
            button: MouseButton::Left,
            click_count: clicks,
            first_mouse: false,
        });
    }

    fn drag(cx: &mut gpui::VisualTestContext, at: Point<Pixels>) {
        cx.simulate_mouse_move(at, MouseButton::Left, gpui::Modifiers::default());
    }

    #[gpui::test]
    fn a_drag_follows_the_pointer_outside_the_field(cx: &mut gpui::TestAppContext) {
        let (editor, field, cx) = host(cx, "first line\nsecond line\nthird line");
        let len = "first line\nsecond line\nthird line".len();
        let second = "first line\n".len();
        // Press at the start of the second line.
        press(cx, point(field.left() + px(0.5), field.top() + px(33.)), 1);
        assert_eq!(selection(&editor, cx), (second..second, true));
        // Below the field: to the end of the text.
        drag(cx, point(field.left() + px(20.), field.bottom() + px(30.)));
        assert_eq!(selection(&editor, cx), (second..len, true));
        // Above it: to the start.
        drag(cx, point(field.left() + px(20.), field.top() - px(40.)));
        assert_eq!(selection(&editor, cx), (0..second, true));
        // Left and right of it: the nearest place on the pointer's row.
        let third = "first line\nsecond line\n".len();
        drag(cx, point(field.left() - px(50.), field.top() + px(55.)));
        assert_eq!(selection(&editor, cx), (second..third, true));
        drag(cx, point(field.right() + px(200.), field.top() + px(55.)));
        assert_eq!(selection(&editor, cx), (second..len, true));
        drag(cx, point(field.right() + px(200.), field.top() + px(5.)));
        assert_eq!(selection(&editor, cx), ("first line".len()..second, true));
        // A release outside ends the drag; later moves leave the selection alone.
        cx.simulate_mouse_up(
            point(field.right() + px(200.), field.bottom() + px(90.)),
            MouseButton::Left,
            gpui::Modifiers::default(),
        );
        assert_eq!(selection(&editor, cx), ("first line".len()..second, false));
        drag(cx, point(field.left(), field.bottom() + px(30.)));
        assert_eq!(selection(&editor, cx), ("first line".len()..second, false));
    }

    #[gpui::test]
    fn a_press_in_the_padding_stays_a_click(cx: &mut gpui::TestAppContext) {
        let (editor, field, cx) = host(cx, "some text");
        press(cx, point(field.left() + px(0.5), field.top() - px(8.)), 1);
        assert_eq!(selection(&editor, cx), (0..0, true));
        // A jitter inside the padding leaves the caret collapsed.
        drag(cx, point(field.left() + px(0.5), field.top() - px(7.)));
        assert_eq!(selection(&editor, cx), (0..0, true));
        // Under the box: the end of the text.
        drag(cx, point(field.left() + px(0.5), field.bottom() + px(30.)));
        assert_eq!(selection(&editor, cx), (0.."some text".len(), true));
        // Back in the padding under the text: the last row at the pointer's x.
        drag(cx, point(field.left() + px(0.5), field.bottom() + px(8.)));
        assert_eq!(selection(&editor, cx), (0..0, true));
    }

    #[gpui::test]
    fn a_move_without_the_button_ends_a_stuck_drag(cx: &mut gpui::TestAppContext) {
        let (editor, field, cx) = host(cx, "some text");
        press(cx, point(field.left() + px(0.5), field.top() + px(5.)), 1);
        assert!(selection(&editor, cx).1);
        cx.simulate_mouse_move(
            point(field.right() + px(100.), field.top()),
            None,
            gpui::Modifiers::default(),
        );
        assert_eq!(selection(&editor, cx), (0..0, false));
        drag(cx, point(field.right() + px(100.), field.top() + px(5.)));
        assert_eq!(selection(&editor, cx), (0..0, false));
    }

    #[gpui::test]
    fn a_double_press_drags_by_words(cx: &mut gpui::TestAppContext) {
        let (editor, field, cx) = host(cx, "alpha beta gamma");
        press(cx, point(field.left() + px(1.), field.top() + px(5.)), 2);
        assert_eq!(selection(&editor, cx), (0..6, true));
        drag(cx, point(field.right() + px(100.), field.top() + px(5.)));
        assert_eq!(selection(&editor, cx), (0.."alpha beta gamma".len(), true));
        cx.simulate_mouse_up(
            point(field.right() + px(100.), field.top()),
            MouseButton::Left,
            gpui::Modifiers::default(),
        );
        assert!(!selection(&editor, cx).1);
    }
}
