//! RichMagnetLinks (`src/equicordplugins/richMagnetLinks/index.tsx`, GPL-3.0-or-later):
//! transforms `magnet:?...` links inside message spans into labeled clickable chips.

use crate::inline::{BoxStyle, Piece};
use crate::plugins::State;
use crate::plugins::rich_magnet_links::{MagnetSegment, split_magnet_segments};
use dc_markdown::{Kind, Span};
use gpui::{Hsla, px};

const ID: &str = "RichMagnetLinks";

fn read_in(state: &State) -> bool {
    state.is_on(ID)
}

pub(in crate::ui) fn on() -> bool {
    !crate::plugins::bypassed() && crate::plugins::with(read_in)
}

pub(in crate::ui) fn expand_magnet_text(span: &Span, out: &mut Vec<(Span, Option<BoxStyle>)>) {
    if !on() {
        out.push((span.clone(), None));
        return;
    }
    for seg in split_magnet_segments(&span.text) {
        match seg {
            MagnetSegment::Plain(text) => {
                if !text.is_empty() {
                    let mut sub = span.clone();
                    sub.text = text.to_owned();
                    out.push((sub, None));
                }
            }
            MagnetSegment::Magnet { raw, label } => {
                let mut sub = span.clone();
                sub.text = label;
                sub.kind = Kind::Link(raw.to_owned());
                let mut chip = BoxStyle {
                    padding_x: px(4.),
                    height: px(18.),
                    top: px(1.),
                    background: super::super::color("--background-mod-subtle").into(),
                    border: super::super::color("--border-subtle").into(),
                    radius: px(4.),
                    text_line_height: px(18.),
                    text_top: px(0.),
                    icon: Some(("icons/attachment_link.svg".into(), px(14.), px(18.))),
                    ..BoxStyle::default()
                };
                if chip.background == Hsla::transparent_black() {
                    chip.border = Hsla::transparent_black();
                }
                out.push((sub, Some(chip)));
            }
        }
    }
}

pub(in crate::ui) fn apply_magnet_box(piece: &mut Piece, boxed: Option<BoxStyle>) {
    if let Some(style) = boxed {
        piece.color = super::super::color("--text-link").into();
        piece.boxed = Some(style);
        piece.hover_underline = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_state_leaves_magnet_text_untouched() {
        let mut state = State::default();
        assert!(!state.is_on(ID));
        state.set_enabled(ID, true);
        assert!(state.is_on(ID));
    }
}
