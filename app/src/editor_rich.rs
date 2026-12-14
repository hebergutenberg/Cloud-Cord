//! A paragraph of the editor as laid out lines: plain text through gpui's wrapped line, or, when the paragraph holds
//! voids (`crate::editor_atoms`), text pieces and void boxes side by side, since a text run cannot carry a box's
//! padding, radius, icon or picture.
//!
//! A void box is module 787564's `inlineElement_T14dfz inlineVoid_T14dfz` span (`display:inline-block`) holding the
//! mention of module 332173 (`.wrapper_NDaLCQ`: `--mention-background`, 3px radius, `--mention-foreground`,
//! `--font-weight-medium`, `padding:0 2px`), drawn as the message pills are, or a custom emoji (`.emoji`: 1.375em,
//! `vertical-align:bottom`). It never breaks across rows.
//!
//! Inline code does break across rows: `.editor_SHcSVi` sets `word-break: break-word`, which the code span inherits,
//! so a row breaks at the last line-break opportunity that fits and, when a run has none, between graphemes.

use super::{EditorStyle, TokenSpan};
use gpui::{
    App, Bounds, Corners, Hsla, Pixels, Point, ShapedLine, SharedString, TextAlign, TextRun,
    TransformationMatrix, Window, WrappedLine, fill, point, px, size,
};
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

/// How the composer draws one void, decided by the view that owns the data (names, roles, channels, pictures).
#[derive(Clone, Debug)]
pub struct AtomLook {
    /// What the box shows (`@Name`, `#channel`, or the raw token of someone the client does not know).
    pub label: String,
    pub color: Hsla,
    pub weight: f32,
    /// A pill: its background, horizontal padding, height, top and radius (the message pill's `BoxStyle`).
    pub pill: Option<Pill>,
    /// An icon before the label (a channel's), with its size and the room it takes.
    pub icon: Option<(SharedString, Pixels, Pixels)>,
    /// A picture in place of the label (a custom emoji), with its side.
    pub image: Option<(Arc<gpui::Image>, Pixels)>,
    /// What Copy writes for it (`mode: "plain"` of module 323350).
    pub copy: String,
    /// `preventSelection` of module 787564: a press on the box neither moves the caret nor starts a selection.
    pub prevent_selection: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct Pill {
    pub background: Hsla,
    pub padding_x: Pixels,
    pub height: Pixels,
    pub top: Pixels,
    pub radius: Pixels,
}

pub(super) enum Line {
    /// A paragraph of one size, moved down by the shift (subtext sits on the 16px line's baseline).
    Plain(WrappedLine, Pixels),
    Rich(RichLine),
}

/// Inline code (`.inlineCode_nsjAhz` with its `before_`/`after_` delimiters): `--font-code` at 85%, on
/// `--background-code` inside a 1px `--border-muted` border with `--radius-xs` corners at the ends, sitting on the
/// line's baseline.
#[derive(Clone, Copy, Debug)]
pub struct CodeStyle {
    pub size: Pixels,
    /// How far the code's text is moved down from where gpui centres it, to the 16px line's baseline.
    pub shift: Pixels,
    /// The box's top and height in the row (the code font's content area and the two border pixels).
    pub box_top: Pixels,
    pub box_height: Pixels,
    pub background: Hsla,
    pub border: Hsla,
    pub radius: Pixels,
}

/// The part of an inline code span on one row: `open` where it holds the span's start (the `before_inlineCode` side
/// with its border and corners) and `close` where it holds the end (`after_inlineCode`); a row break leaves the side
/// open, as the middle `.inlineCode_nsjAhz` has neither inline border.
#[derive(Clone, Copy, Debug)]
struct CodePiece {
    style: CodeStyle,
    open: bool,
    close: bool,
}

/// `.searchToken_tknKcK`: an `inline-flex` box of `22px`, `padding: 1px var(--space-4)`, a 1px `--border-muted` border
/// on `--background-surface-highest`, `--radius-xs` corners, `top: -1px`. `.searchFilter_tknKcK` squares its right
/// corners and drops its right border where an answer follows; `.searchAnswer_tknKcK` squares its left corners, drops
/// its left border and padding, and takes `margin-inline: -2px 2px`; a filter right after a filter pads 2px at the
/// start.
#[derive(Clone, Copy, Debug)]
struct TokenBox {
    margin_left: Pixels,
    margin_right: Pixels,
    border_left: Pixels,
    border_right: Pixels,
    padding_left: Pixels,
    padding_right: Pixels,
    radii: Corners<Pixels>,
}

const TOKEN_HEIGHT: f32 = 22.;
const TOKEN_TOP: f32 = -1.;
const TOKEN_BORDER: f32 = 1.;
const TOKEN_PADDING: f32 = 4.;
const TOKEN_RADIUS: f32 = 4.;

impl TokenBox {
    /// The box of token `index` of `tokens`, which sit against each other where their ranges touch.
    fn of(tokens: &[TokenSpan], index: usize) -> Self {
        let token = &tokens[index];
        let touches_before = index > 0 && tokens[index - 1].range.end == token.range.start;
        let after_filter = touches_before && tokens[index - 1].filter;
        let before_answer = tokens
            .get(index + 1)
            .is_some_and(|next| next.range.start == token.range.end && !next.filter);
        let (border, padding, radius) = (px(TOKEN_BORDER), px(TOKEN_PADDING), px(TOKEN_RADIUS));
        if token.filter {
            Self {
                margin_left: px(0.),
                margin_right: px(0.),
                border_left: border,
                border_right: if before_answer { px(0.) } else { border },
                padding_left: if after_filter { px(2.) } else { padding },
                padding_right: padding,
                radii: Corners {
                    top_left: radius,
                    bottom_left: radius,
                    top_right: px(0.),
                    bottom_right: px(0.),
                },
            }
        } else {
            let attached = after_filter;
            Self {
                margin_left: px(-2.),
                margin_right: px(2.),
                border_left: if attached { px(0.) } else { border },
                border_right: border,
                padding_left: if attached { px(0.) } else { padding },
                padding_right: padding,
                radii: Corners {
                    top_left: if attached { px(0.) } else { radius },
                    bottom_left: if attached { px(0.) } else { radius },
                    top_right: radius,
                    bottom_right: radius,
                },
            }
        }
    }

    /// Where the text starts, from the start of the box's margin.
    fn text_dx(&self) -> Pixels {
        self.margin_left + self.border_left + self.padding_left
    }

    /// The room the box takes in the line around a text of `text` width.
    fn advance(&self, text: Pixels) -> Pixels {
        self.text_dx() + text + self.padding_right + self.border_right + self.margin_right
    }
}

pub(super) struct RichLine {
    rows: Vec<Row>,
}

struct Row {
    start: usize,
    end: usize,
    width: Pixels,
    pieces: Vec<Piece>,
}

struct Piece {
    range: Range<usize>,
    x: Pixels,
    width: Pixels,
    body: Body,
}

enum Body {
    Text(ShapedLine, Option<CodePiece>),
    Token(ShapedLine, TokenBox),
    Atom {
        look: Rc<AtomLook>,
        label: Option<ShapedLine>,
    },
}

impl Line {
    pub(super) fn height(&self, line_height: Pixels) -> Pixels {
        match self {
            Line::Plain(line, _) => line.size(line_height).height.max(line_height),
            Line::Rich(rich) => (line_height * rich.rows.len() as f32).max(line_height),
        }
    }

    pub(super) fn width(&self, line_height: Pixels) -> Pixels {
        match self {
            Line::Plain(line, _) => line.size(line_height).width,
            Line::Rich(rich) => rich
                .rows
                .iter()
                .map(|row| row.width)
                .fold(px(0.), Pixels::max),
        }
    }

    pub(super) fn position(&self, local: usize, line_height: Pixels) -> Option<Point<Pixels>> {
        match self {
            Line::Plain(line, _) => line.position_for_index(local, line_height),
            Line::Rich(rich) => {
                let index = rich.rows.iter().rposition(|row| row.start <= local)?;
                Some(point(
                    rich.rows[index].x_at(local),
                    line_height * index as f32,
                ))
            }
        }
    }

    pub(super) fn closest(&self, at: Point<Pixels>, line_height: Pixels) -> usize {
        match self {
            Line::Plain(line, _) => line
                .closest_index_for_position(at, line_height)
                .unwrap_or_else(|nearest| nearest),
            Line::Rich(rich) => {
                let Some(row) = rich.row_at(at.y, line_height) else {
                    return 0;
                };
                for piece in &row.pieces {
                    if at.x < piece.x + piece.width {
                        return match &piece.body {
                            Body::Text(shaped, _) => {
                                piece.range.start
                                    + shaped.closest_index_for_x((at.x - piece.x).max(px(0.)))
                            }
                            Body::Token(shaped, look) => {
                                piece.range.start
                                    + shaped.closest_index_for_x(
                                        (at.x - piece.x - look.text_dx()).max(px(0.)),
                                    )
                            }
                            Body::Atom { .. } if at.x < piece.x + piece.width / 2. => {
                                piece.range.start
                            }
                            Body::Atom { .. } => piece.range.end,
                        };
                    }
                }
                row.end
            }
        }
    }

    /// The void under `at`, if any.
    pub(super) fn atom_at(
        &self,
        at: Point<Pixels>,
        line_height: Pixels,
    ) -> Option<(Range<usize>, Rc<AtomLook>)> {
        let Line::Rich(rich) = self else {
            return None;
        };
        let row = rich.row_at(at.y, line_height)?;
        row.pieces.iter().find_map(|piece| match &piece.body {
            Body::Atom { look, .. } if piece.x <= at.x && at.x < piece.x + piece.width => {
                Some((piece.range.clone(), look.clone()))
            }
            _ => None,
        })
    }

    /// The boxes that cover `from..to` (offsets in the paragraph), row by row, from the paragraph's top left.
    pub(super) fn rects(&self, from: usize, to: usize, line_height: Pixels) -> Vec<Bounds<Pixels>> {
        let mut result = Vec::new();
        match self {
            Line::Plain(line, _) => {
                let layout = &line.unwrapped_layout;
                let ends = line
                    .wrap_boundaries
                    .iter()
                    .map(|boundary| layout.runs[boundary.run_ix].glyphs[boundary.glyph_ix].index)
                    .chain([line.len()]);
                let mut row_start = 0;
                for (row, row_end) in ends.enumerate() {
                    let first = from.max(row_start);
                    let last = to.min(row_end);
                    if first < last {
                        let origin = layout.x_for_index(row_start);
                        let left = layout.x_for_index(first) - origin;
                        let right = layout.x_for_index(last) - origin;
                        result.push(Bounds::new(
                            point(left.min(right), line_height * row as f32),
                            size((right - left).abs(), line_height),
                        ));
                    }
                    row_start = row_end;
                }
            }
            Line::Rich(rich) => {
                for (index, row) in rich.rows.iter().enumerate() {
                    let first = from.max(row.start);
                    let last = to.min(row.end);
                    if first < last {
                        let from_x = row.x_at(first);
                        let to_x = row.x_at(last);
                        let left = from_x.min(to_x);
                        let right = from_x.max(to_x);
                        result.push(Bounds::new(
                            point(left, line_height * index as f32),
                            size(right - left, line_height),
                        ));
                    }
                }
            }
        }
        result
    }

    pub(super) fn paint(
        &self,
        origin: Point<Pixels>,
        line_height: Pixels,
        window: &mut Window,
        cx: &mut App,
    ) {
        match self {
            Line::Plain(line, shift) => {
                let at = point(origin.x, origin.y + *shift);
                let _ = line.paint(at, line_height, TextAlign::Left, None, window, cx);
            }
            Line::Rich(rich) => {
                for (index, row) in rich.rows.iter().enumerate() {
                    let top = origin.y + line_height * index as f32;
                    for piece in &row.pieces {
                        let left = origin.x + piece.x;
                        match &piece.body {
                            Body::Text(shaped, code) => {
                                let mut text_top = top;
                                if let Some(code) = code {
                                    paint_code_box(code, piece, left, top, window);
                                    text_top += code.style.shift;
                                }
                                let _ = shaped.paint(
                                    point(left, text_top),
                                    line_height,
                                    TextAlign::Left,
                                    None,
                                    window,
                                    cx,
                                );
                            }
                            Body::Token(shaped, look) => {
                                paint_token_box(look, shaped, left, top, line_height, window);
                                let _ = shaped.paint(
                                    point(left + look.text_dx(), top + px(TOKEN_TOP)),
                                    line_height,
                                    TextAlign::Left,
                                    None,
                                    window,
                                    cx,
                                );
                            }
                            Body::Atom { look, label } => {
                                paint_atom(
                                    look,
                                    label.as_ref(),
                                    left,
                                    top,
                                    piece.width,
                                    line_height,
                                    window,
                                    cx,
                                );
                            }
                        }
                    }
                }
            }
        }
    }
}

/// The code's box on one row, from the opening backticks (`before_inlineCode`: left border and corners) to the
/// closing ones (`after_inlineCode`: right border and corners); a side cut by a row break has neither.
fn paint_code_box(code: &CodePiece, piece: &Piece, left: Pixels, top: Pixels, window: &mut Window) {
    let style = &code.style;
    let bounds = Bounds::new(
        point(left, top + style.box_top),
        size(piece.width, style.box_height),
    );
    let (start, end) = (
        if code.open { style.radius } else { px(0.) },
        if code.close { style.radius } else { px(0.) },
    );
    window.paint_quad(gpui::quad(
        bounds,
        Corners {
            top_left: start,
            bottom_left: start,
            top_right: end,
            bottom_right: end,
        },
        style.background,
        gpui::Edges {
            top: px(1.),
            right: if code.close { px(1.) } else { px(0.) },
            bottom: px(1.),
            left: if code.open { px(1.) } else { px(0.) },
        },
        style.border,
        gpui::BorderStyle::Solid,
    ));
}

/// The token's box, centred in the row and moved up by `top: -1px`; its text is centred in it the same way.
fn paint_token_box(
    look: &TokenBox,
    shaped: &ShapedLine,
    left: Pixels,
    top: Pixels,
    line_height: Pixels,
    window: &mut Window,
) {
    let width = look.border_left
        + look.padding_left
        + shaped.width
        + look.padding_right
        + look.border_right;
    let height = px(TOKEN_HEIGHT);
    let bounds = Bounds::new(
        point(
            left + look.margin_left,
            top + (line_height - height) / 2. + px(TOKEN_TOP),
        ),
        size(width, height),
    );
    window.paint_quad(gpui::quad(
        bounds,
        look.radii,
        Hsla::from(crate::ui::color("--background-surface-highest")),
        gpui::Edges {
            top: px(TOKEN_BORDER),
            right: look.border_right,
            bottom: px(TOKEN_BORDER),
            left: look.border_left,
        },
        Hsla::from(crate::ui::color("--border-muted")),
        gpui::BorderStyle::Solid,
    ));
}

#[allow(clippy::too_many_arguments)]
fn paint_atom(
    look: &AtomLook,
    label: Option<&ShapedLine>,
    left: Pixels,
    top: Pixels,
    width: Pixels,
    line_height: Pixels,
    window: &mut Window,
    cx: &mut App,
) {
    if let Some((image, side)) = &look.image {
        if let Some(data) = image.clone().use_render_image(window, cx) {
            // `vertical-align: bottom` on the row; Chromium snaps replaced images to whole pixels.
            let at = point(left.round(), (top + line_height - *side).round());
            let area = Bounds::new(at, size(*side, *side));
            let frame = crate::ui::frame_clock::frame_index(&data, window, cx);
            let _ = window.paint_image(area, area, Corners::default(), data, frame, false);
        }
        return;
    }
    let mut text_left = left;
    if let Some(pill) = &look.pill {
        window.paint_quad(
            fill(
                Bounds::new(point(left, top + pill.top), size(width, pill.height)),
                pill.background,
            )
            .corner_radii(pill.radius),
        );
        text_left += pill.padding_x;
        if let Some((path, icon_size, room)) = &look.icon {
            let at = point(text_left, top + pill.top + (pill.height - *icon_size) / 2.);
            let _ = window.paint_svg(
                Bounds::new(at, size(*icon_size, *icon_size)),
                path.clone(),
                None,
                TransformationMatrix::unit(),
                look.color,
                cx,
            );
            text_left += *room;
        }
    }
    if let Some(label) = label {
        let _ = label.paint(
            point(text_left, top),
            line_height,
            TextAlign::Left,
            None,
            window,
            cx,
        );
    }
}

impl RichLine {
    fn row_at(&self, y: Pixels, line_height: Pixels) -> Option<&Row> {
        let index = (f32::from(y) / f32::from(line_height)).floor().max(0.) as usize;
        self.rows.get(index.min(self.rows.len().checked_sub(1)?))
    }
}

impl Row {
    fn x_at(&self, local: usize) -> Pixels {
        for piece in &self.pieces {
            if piece.range.start <= local && local <= piece.range.end {
                return match &piece.body {
                    Body::Text(shaped, _) => {
                        piece.x + shaped.x_for_index(local - piece.range.start)
                    }
                    Body::Token(shaped, look) => {
                        piece.x + look.text_dx() + shaped.x_for_index(local - piece.range.start)
                    }
                    Body::Atom { .. } if local == piece.range.start => piece.x,
                    Body::Atom { .. } => piece.x + piece.width,
                };
            }
        }
        self.width
    }
}

/// The runs of `range` out of a paragraph's runs.
fn slice_runs(runs: &[TextRun], range: &Range<usize>) -> Vec<TextRun> {
    let mut out = Vec::new();
    let mut at = 0;
    for run in runs {
        let (from, to) = (at.max(range.start), (at + run.len).min(range.end));
        if from < to {
            let mut part = run.clone();
            part.len = to - from;
            out.push(part);
        }
        at += run.len;
    }
    out
}

/// One grapheme of text, or one whole box, as the row breaker sees it.
#[derive(Clone, Copy, Debug)]
struct Cell {
    /// Its byte offset in the paragraph.
    at: usize,
    width: f32,
    /// A space or tab: it hangs past the row's end rather than breaking it.
    space: bool,
}

/// The graphemes of `text` (at `base` in the paragraph) with their widths in `shaped`, the same text laid out.
fn grapheme_cells(text: &str, base: usize, shaped: &ShapedLine, cells: &mut Vec<Cell>) {
    let bounds: Vec<usize> = icu_segmenter::GraphemeClusterSegmenter::new()
        .segment_str(text)
        .collect();
    // Glyph starts with their x. In byte order (left-to-right text) one forward walk finds every boundary's x, read as
    // `x_for_index` reads it (the first glyph at or after the offset), which would scan from the start each time.
    let glyphs: Vec<(usize, Pixels)> = shaped
        .runs
        .iter()
        .flat_map(|run| {
            run.glyphs
                .iter()
                .map(|glyph| (glyph.index, glyph.position.x))
        })
        .collect();
    let ordered = glyphs.is_sorted_by_key(|(index, _)| *index);
    let mut next = 0;
    let mut x_at = |offset: usize| {
        if !ordered {
            return shaped.x_for_index(offset);
        }
        while next < glyphs.len() && glyphs[next].0 < offset {
            next += 1;
        }
        glyphs.get(next).map_or(shaped.width, |(_, x)| *x)
    };
    let mut left = x_at(0);
    for pair in bounds.windows(2) {
        let (from, to) = (pair[0], pair[1]);
        let right = x_at(to);
        let width = f32::from(right - left).abs();
        left = right;
        cells.push(Cell {
            at: base + from,
            width,
            space: matches!(&text[from..to], " " | "\t"),
        });
    }
}

/// Where rows start (after the first), breaking `cells` to `limit`: at the last opportunity (a byte offset out of
/// `opportunities`) on the row; where the row has none, before the grapheme that overflows (`word-break:
/// break-word`). A cell wider than the row stays whole on a row of its own.
fn break_rows(cells: &[Cell], opportunities: &[usize], limit: f32) -> Vec<usize> {
    let mut breaks = Vec::new();
    let mut start = 0;
    let mut width = 0.;
    let mut last = None;
    let mut index = 0;
    while index < cells.len() {
        let cell = cells[index];
        if index > start && opportunities.binary_search(&cell.at).is_ok() {
            last = Some(index);
        }
        width += cell.width;
        if width > limit && !cell.space && index > start {
            let at = last.unwrap_or(index);
            breaks.push(cells[at].at);
            // The cells carried to the new row are measured again: a word longer than the row breaks within.
            start = at;
            index = at;
            width = 0.;
            last = None;
            continue;
        }
        index += 1;
    }
    breaks
}

/// A paragraph with voids: `atoms` are byte ranges of `paragraph` with their looks, `runs` style the whole paragraph.
#[allow(clippy::too_many_arguments)]
pub(super) fn rich_line(
    paragraph: &str,
    atoms: &[(Range<usize>, Rc<AtomLook>)],
    // Inline code spans with their look.
    code: Option<(&[Range<usize>], CodeStyle)>,
    // The search box's filter and answer boxes.
    tokens: &[TokenSpan],
    runs: &[TextRun],
    style: &EditorStyle,
    width: Option<Pixels>,
    window: &Window,
) -> RichLine {
    let system = window.text_system();
    let font_size = px(style.size);
    // The paragraph as text stretches and voids, in order.
    enum Item {
        Text(Range<usize>),
        Code(Range<usize>, Box<ShapedLine>),
        Token(Range<usize>, Box<ShapedLine>, TokenBox),
        Atom(Range<usize>, Rc<AtomLook>, Option<Box<ShapedLine>>, Pixels),
    }
    let mut items = Vec::new();
    let mut at = 0;
    for (range, look) in atoms {
        if at < range.start {
            items.push(Item::Text(at..range.start));
        }
        let (label, box_width) = match &look.image {
            Some((_, side)) => (None, *side),
            None => {
                let mut font = style.font.clone();
                font.weight = gpui::FontWeight(look.weight);
                let run = TextRun {
                    len: look.label.len(),
                    font,
                    color: look.color,
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                };
                let shaped = system.shape_line(
                    SharedString::from(look.label.clone()),
                    font_size,
                    &[run],
                    None,
                );
                let padding = look.pill.map_or(px(0.), |pill| pill.padding_x);
                let room = look.icon.as_ref().map_or(px(0.), |(_, _, room)| *room);
                let width = shaped.width + padding * 2. + room;
                (Some(Box::new(shaped)), width)
            }
        };
        items.push(Item::Atom(range.clone(), look.clone(), label, box_width));
        at = range.end;
    }
    if at < paragraph.len() {
        items.push(Item::Text(at..paragraph.len()));
    }
    // Inline code spans, shaped at the code's own size.
    if let Some((codes, code)) = code {
        let mut split = Vec::new();
        for item in items {
            let Item::Text(range) = item else {
                split.push(item);
                continue;
            };
            let mut at = range.start;
            for span in codes
                .iter()
                .filter(|span| range.start <= span.start && span.end <= range.end)
            {
                if at < span.start {
                    split.push(Item::Text(at..span.start));
                }
                let shaped = system.shape_line(
                    SharedString::from(paragraph[span.clone()].to_owned()),
                    code.size,
                    &slice_runs(runs, span),
                    None,
                );
                split.push(Item::Code(span.clone(), Box::new(shaped)));
                at = span.end;
            }
            if at < range.end {
                split.push(Item::Text(at..range.end));
            }
        }
        items = split;
    }
    // Filter and answer boxes: each stays whole on a row, shaped at the field's size.
    if !tokens.is_empty() {
        let mut split = Vec::new();
        for item in items {
            let Item::Text(range) = item else {
                split.push(item);
                continue;
            };
            let mut at = range.start;
            for (index, span) in tokens.iter().enumerate() {
                if span.range.start < at || span.range.end > range.end {
                    continue;
                }
                if at < span.range.start {
                    split.push(Item::Text(at..span.range.start));
                }
                let shaped = system.shape_line(
                    SharedString::from(paragraph[span.range.clone()].to_owned()),
                    font_size,
                    &slice_runs(runs, &span.range),
                    None,
                );
                split.push(Item::Token(
                    span.range.clone(),
                    Box::new(shaped),
                    TokenBox::of(tokens, index),
                ));
                at = span.range.end;
            }
            if at < range.end {
                split.push(Item::Text(at..range.end));
            }
        }
        items = split;
    }
    let breaks: Vec<usize> = match width {
        // Code is measured in its own font, which gpui's one-font wrapper cannot do.
        Some(width) if code.is_some() => {
            let mut cells = Vec::new();
            // The text the break opportunities are found in: a box stands in as letters, which keep it attached to
            // the words beside it, as gpui's wrapper does.
            let mut probe = String::with_capacity(paragraph.len());
            for item in &items {
                match item {
                    Item::Text(range) => {
                        let shaped = system.shape_line(
                            SharedString::from(paragraph[range.clone()].to_owned()),
                            font_size,
                            &slice_runs(runs, range),
                            None,
                        );
                        grapheme_cells(&paragraph[range.clone()], range.start, &shaped, &mut cells);
                        probe.push_str(&paragraph[range.clone()]);
                    }
                    Item::Code(range, shaped) => {
                        grapheme_cells(&paragraph[range.clone()], range.start, shaped, &mut cells);
                        probe.push_str(&paragraph[range.clone()]);
                    }
                    Item::Token(range, shaped, look) => {
                        cells.push(Cell {
                            at: range.start,
                            width: f32::from(look.advance(shaped.width)),
                            space: false,
                        });
                        probe.extend(std::iter::repeat_n('a', range.len()));
                    }
                    Item::Atom(range, _, _, width) => {
                        cells.push(Cell {
                            at: range.start,
                            width: f32::from(*width),
                            space: false,
                        });
                        probe.extend(std::iter::repeat_n('a', range.len()));
                    }
                }
            }
            let opportunities: Vec<usize> =
                icu_segmenter::LineSegmenter::new_for_non_complex_scripts(Default::default())
                    .segment_str(&probe)
                    .collect();
            break_rows(&cells, &opportunities, f32::from(width))
        }
        Some(width) => {
            let fragments: Vec<gpui::LineFragment> = items
                .iter()
                .map(|item| match item {
                    Item::Text(range) => gpui::LineFragment::text(&paragraph[range.clone()]),
                    Item::Code(range, shaped) => {
                        gpui::LineFragment::element(shaped.width, range.len())
                    }
                    Item::Token(range, shaped, look) => {
                        gpui::LineFragment::element(look.advance(shaped.width), range.len())
                    }
                    Item::Atom(range, _, _, width) => {
                        gpui::LineFragment::element(*width, range.len())
                    }
                })
                .collect();
            let mut wrapper = system.line_wrapper(style.font.clone(), font_size);
            wrapper
                .wrap_line(&fragments, width, gpui::IndentAdjustment::NoIndent)
                .map(|boundary| boundary.ix)
                .collect()
        }
        None => Vec::new(),
    };
    let mut edges = vec![0];
    edges.extend(breaks);
    edges.push(paragraph.len());
    let mut rows = Vec::new();
    for pair in edges.windows(2) {
        let (start, end) = (pair[0], pair[1]);
        let mut pieces = Vec::new();
        let mut x = px(0.);
        for item in &items {
            match item {
                Item::Text(range) => {
                    let (from, to) = (range.start.max(start), range.end.min(end));
                    if from >= to {
                        continue;
                    }
                    let piece_runs = slice_runs(runs, &(from..to));
                    let shaped = system.shape_line(
                        SharedString::from(paragraph[from..to].to_owned()),
                        font_size,
                        &piece_runs,
                        None,
                    );
                    let width = shaped.width;
                    pieces.push(Piece {
                        range: from..to,
                        x,
                        width,
                        body: Body::Text(shaped, None),
                    });
                    x += width;
                }
                Item::Code(range, shaped) => {
                    let (from, to) = (range.start.max(start), range.end.min(end));
                    if from >= to {
                        continue;
                    }
                    let shaped = if from == range.start && to == range.end {
                        (**shaped).clone()
                    } else {
                        system.shape_line(
                            SharedString::from(paragraph[from..to].to_owned()),
                            code.map_or(font_size, |(_, style)| style.size),
                            &slice_runs(runs, &(from..to)),
                            None,
                        )
                    };
                    let width = shaped.width;
                    let look = code.map(|(_, style)| CodePiece {
                        style,
                        open: from == range.start,
                        close: to == range.end,
                    });
                    pieces.push(Piece {
                        range: from..to,
                        x,
                        width,
                        body: Body::Text(shaped, look),
                    });
                    x += width;
                }
                Item::Token(range, shaped, look) => {
                    if range.start < start || range.start >= end {
                        continue;
                    }
                    let width = look.advance(shaped.width);
                    pieces.push(Piece {
                        range: range.clone(),
                        x,
                        width,
                        body: Body::Token((**shaped).clone(), *look),
                    });
                    x += width;
                }
                Item::Atom(range, look, label, width) => {
                    if range.start < start || range.start >= end {
                        continue;
                    }
                    pieces.push(Piece {
                        range: range.clone(),
                        x,
                        width: *width,
                        body: Body::Atom {
                            look: look.clone(),
                            label: label.as_deref().cloned(),
                        },
                    });
                    x += *width;
                }
            }
        }
        rows.push(Row {
            start,
            end,
            width: x,
            pieces,
        });
    }
    RichLine { rows }
}

#[cfg(test)]
mod break_tests {
    use super::*;

    /// Every character 10px wide, opportunities from the line segmenter.
    fn rows(text: &str, limit: f32) -> Vec<&str> {
        let cells: Vec<Cell> = text
            .char_indices()
            .map(|(at, character)| Cell {
                at,
                width: 10.,
                space: matches!(character, ' ' | '\t'),
            })
            .collect();
        let opportunities: Vec<usize> =
            icu_segmenter::LineSegmenter::new_for_non_complex_scripts(Default::default())
                .segment_str(text)
                .collect();
        let mut edges = vec![0];
        edges.extend(break_rows(&cells, &opportunities, limit));
        edges.push(text.len());
        edges
            .windows(2)
            .map(|pair| &text[pair[0]..pair[1]])
            .collect()
    }

    #[test]
    fn a_long_run_of_inline_code_breaks_between_graphemes_at_the_row_width() {
        let code = format!("`{}`", "a".repeat(23));
        assert_eq!(rows(&code, 100.), ["`aaaaaaaaa", "aaaaaaaaaa", "aaaa`"]);
    }

    #[test]
    fn a_word_too_long_for_its_row_moves_to_the_next_before_breaking_within() {
        let text = format!("hi `{}`", "b".repeat(12));
        assert_eq!(rows(&text, 100.), ["hi ", "`bbbbbbbbb", "bbb`"]);
    }

    #[test]
    fn code_breaks_at_its_own_spaces_first_and_spaces_hang_at_the_row_end() {
        assert_eq!(rows("`abcd efgh ij`", 100.), ["`abcd efgh ", "ij`"]);
        // The space after a full row overhangs it instead of pushing the next word down early.
        assert_eq!(rows("abcdefghij klm", 100.), ["abcdefghij ", "klm"]);
    }

    #[test]
    fn a_box_wider_than_the_row_stays_whole() {
        let cells = [
            Cell {
                at: 0,
                width: 30.,
                space: false,
            },
            Cell {
                at: 1,
                width: 150.,
                space: false,
            },
            Cell {
                at: 7,
                width: 10.,
                space: false,
            },
        ];
        assert_eq!(break_rows(&cells, &[0, 8], 100.), [1, 7]);
    }
}

#[cfg(test)]
mod token_tests {
    use super::*;

    fn span(range: Range<usize>, filter: bool) -> TokenSpan {
        TokenSpan {
            range,
            filter,
            mutable: !filter,
        }
    }

    #[test]
    fn a_filter_before_its_answer_loses_its_right_border_and_the_answer_its_left() {
        let tokens = [span(0..3, true), span(3..11, false)];
        let filter = TokenBox::of(&tokens, 0);
        let answer = TokenBox::of(&tokens, 1);
        assert_eq!(filter.border_left, px(1.));
        assert_eq!(filter.border_right, px(0.));
        assert_eq!(filter.radii.top_right, px(0.));
        assert_eq!(filter.radii.top_left, px(4.));
        assert_eq!(answer.border_left, px(0.));
        assert_eq!(answer.padding_left, px(0.));
        assert_eq!(answer.radii.top_left, px(0.));
        assert_eq!(answer.radii.top_right, px(4.));
        assert_eq!((answer.margin_left, answer.margin_right), (px(-2.), px(2.)));
    }

    #[test]
    fn a_filter_alone_keeps_all_four_borders_and_squares_only_its_right_corners() {
        let tokens = [span(0..3, true)];
        let filter = TokenBox::of(&tokens, 0);
        assert_eq!((filter.border_left, filter.border_right), (px(1.), px(1.)));
        assert_eq!((filter.padding_left, filter.padding_right), (px(4.), px(4.)));
        assert_eq!(filter.radii.bottom_right, px(0.));
    }

    #[test]
    fn a_filter_right_after_a_filter_pads_two_pixels_at_the_start() {
        let tokens = [span(0..3, true), span(3..8, true)];
        assert_eq!(TokenBox::of(&tokens, 1).padding_left, px(2.));
    }

    #[test]
    fn the_room_a_token_takes_adds_text_padding_borders_and_margins() {
        let tokens = [span(0..3, true), span(3..11, false)];
        // The answer: -2 margin, no border or padding on the left, 4 padding, 1 border, 2 margin on the right.
        assert_eq!(TokenBox::of(&tokens, 1).advance(px(40.)), px(45.));
        assert_eq!(TokenBox::of(&tokens, 1).text_dx(), px(-2.));
    }
}
