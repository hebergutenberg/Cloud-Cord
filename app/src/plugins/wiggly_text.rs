//! WigglyText (`src/equicordplugins/wigglyText/index.tsx`, GPL-3.0-or-later):
//! parses `<~...~>`, `^~...~^`, and `)~...~(` markers and computes per-glyph wave offsets.

use std::f32::consts::TAU;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WiggleStyle {
    /// `<~text~>` — circular / sine wiggle.
    Wiggle = 1,
    /// `^~text~^` — vertical bounce.
    Bounce = 2,
    /// `)~text~(` — horizontal sway.
    Sway = 3,
}

impl WiggleStyle {
    pub(crate) fn from_code(code: u8) -> Option<Self> {
        match code {
            1 => Some(Self::Wiggle),
            2 => Some(Self::Bounce),
            3 => Some(Self::Sway),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum WiggleSegment<'a> {
    Plain(&'a str),
    Animated { text: &'a str, style: WiggleStyle },
}

/// Splits text containing closed `<~...~>`, `^~...~^`, or `)~...~(` markers.
pub(crate) fn split_wiggly_segments(input: &str) -> Vec<WiggleSegment<'_>> {
    const MARKERS: &[(&str, &str, WiggleStyle)] = &[
        ("<~", "~>", WiggleStyle::Wiggle),
        ("^~", "~^", WiggleStyle::Bounce),
        (")~", "~(", WiggleStyle::Sway),
    ];
    let mut out = Vec::new();
    let mut pos = 0usize;
    let mut plain_start = 0usize;
    while pos < input.len() {
        let rest = &input[pos..];
        let matched = MARKERS.iter().find_map(|(open, close, style)| {
            let inner_and_tail = rest.strip_prefix(open)?;
            let close_idx = inner_and_tail.find(close)?;
            if close_idx == 0 {
                return None;
            }
            Some((open.len(), close.len(), close_idx, *style))
        });
        if let Some((open_len, close_len, inner_len, style)) = matched {
            if pos > plain_start {
                out.push(WiggleSegment::Plain(&input[plain_start..pos]));
            }
            let inner_start = pos + open_len;
            let inner_end = inner_start + inner_len;
            out.push(WiggleSegment::Animated {
                text: &input[inner_start..inner_end],
                style,
            });
            pos = inner_end + close_len;
            plain_start = pos;
        } else {
            pos += rest.chars().next().map_or(1, char::len_utf8);
        }
    }
    if plain_start < input.len() {
        out.push(WiggleSegment::Plain(&input[plain_start..]));
    }
    out
}

/// Returns per-character `(dx, dy)` pixel offsets at `time_secs` for glyph `glyph_idx`.
pub(crate) fn glyph_offset(
    style: WiggleStyle,
    intensity: f32,
    time_secs: f32,
    glyph_idx: usize,
) -> (f32, f32) {
    let amp = (intensity.clamp(1.0, 10.0) * 0.45).min(6.0);
    let phase = time_secs * TAU * 2.2 - (glyph_idx as f32) * 0.55;
    match style {
        WiggleStyle::Wiggle => (phase.cos() * (amp * 0.55), phase.sin() * amp),
        WiggleStyle::Bounce => (0.0, -(phase.sin().abs()) * amp * 1.15),
        WiggleStyle::Sway => (phase.sin() * amp * 0.9, 0.0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_all_wiggle_markers_and_bounds_offsets() {
        let segs = split_wiggly_segments("hi <~wiggle~> ^~bounce~^ )~sway~( <~unclosed");
        assert_eq!(
            segs,
            vec![
                WiggleSegment::Plain("hi "),
                WiggleSegment::Animated {
                    text: "wiggle",
                    style: WiggleStyle::Wiggle
                },
                WiggleSegment::Plain(" "),
                WiggleSegment::Animated {
                    text: "bounce",
                    style: WiggleStyle::Bounce
                },
                WiggleSegment::Plain(" "),
                WiggleSegment::Animated {
                    text: "sway",
                    style: WiggleStyle::Sway
                },
                WiggleSegment::Plain(" <~unclosed"),
            ]
        );

        let (dx, dy) = glyph_offset(WiggleStyle::Wiggle, 4.0, 0.25, 3);
        assert!(dx.abs() <= 6.0 && dy.abs() <= 6.0);
        let (bx, by) = glyph_offset(WiggleStyle::Bounce, 10.0, 0.4, 1);
        assert_eq!(bx, 0.0);
        assert!(by <= 0.0);
    }
}
