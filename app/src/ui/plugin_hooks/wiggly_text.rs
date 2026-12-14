//! WigglyText (`src/equicordplugins/wigglyText/index.tsx`, GPL-3.0-or-later):
//! expands `<~...~>`, `^~...~^`, and `)~...~(` message text into per-character animated pieces.

use crate::inline::Piece;
use crate::plugins::State;
use crate::plugins::wiggly_text::{WiggleSegment, split_wiggly_segments};
use dc_markdown::Span;

const ID: &str = "WigglyText";

fn read_in(state: &State) -> Option<f32> {
    if !state.is_on(ID) {
        return None;
    }
    Some(
        state
            .value(ID, "intensity")
            .as_f64()
            .unwrap_or(4.0)
            .clamp(1.0, 10.0) as f32,
    )
}

pub(in crate::ui) fn intensity() -> Option<f32> {
    if crate::plugins::bypassed() {
        return None;
    }
    crate::plugins::with(read_in)
}

/// `(style_code, intensity, glyph_index)` attached to one animated glyph span.
pub(in crate::ui) type WiggleDecor = (u8, f32, usize);
pub(in crate::ui) type DecoratedSpan = (Span, Option<WiggleDecor>);

/// Expands `span` into plain sub-spans and per-character animated items.
pub(in crate::ui) fn expand_wiggle_span(span: &Span, out: &mut Vec<DecoratedSpan>) {
    let Some(amp) = intensity() else {
        out.push((span.clone(), None));
        return;
    };
    let mut glyph_idx = 0usize;
    for seg in split_wiggly_segments(&span.text) {
        match seg {
            WiggleSegment::Plain(text) => {
                if !text.is_empty() {
                    let mut sub = span.clone();
                    sub.text = text.to_owned();
                    out.push((sub, None));
                }
            }
            WiggleSegment::Animated { text, style } => {
                let code = style as u8;
                for ch in text.chars() {
                    let mut sub = span.clone();
                    sub.text = ch.to_string();
                    out.push((sub, Some((code, amp, glyph_idx))));
                    glyph_idx = glyph_idx.saturating_add(1);
                }
            }
        }
    }
}

pub(in crate::ui) fn apply_wiggle(piece: &mut Piece, wiggle: Option<(u8, f32, usize)>) {
    piece.wiggle = wiggle;
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn off_state_and_intensity_follow_wiggly_text() {
        let mut state = State::default();
        assert_eq!(read_in(&state), None);
        state.set_enabled(ID, true);
        assert_eq!(read_in(&state), Some(4.0));
        state.set_value(ID, "intensity", &json!(8));
        assert_eq!(read_in(&state), Some(8.0));
    }
}
