//! MessageColors (`src/equicordplugins/messageColors`, GPL-3.0-or-later):
//! parses `#RGB`, `#RRGGBB`, `#RRGGBBAA`, `rgb(...)`, `rgba(...)`, `hsl(...)`, and `hsla(...)` color tokens in text.

use gpui::{Hsla, Rgba};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RenderType {
    Block = 0,
    Foreground = 1,
    Background = 2,
}

impl RenderType {
    pub(crate) fn from_int(v: i64) -> Self {
        match v {
            0 => Self::Block,
            2 => Self::Background,
            _ => Self::Foreground,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BlockDisplayType {
    Left = 0,
    Right = 1,
    Both = 2,
}

impl BlockDisplayType {
    pub(crate) fn from_int(v: i64) -> Self {
        match v {
            0 => Self::Left,
            2 => Self::Both,
            _ => Self::Right,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum ColorSegment<'a> {
    Plain(&'a str),
    Color {
        text: &'a str,
        hsla: Hsla,
        is_dark: bool,
    },
}

fn calc_luminance(r: u8, g: u8, b: u8) -> f32 {
    0.2126 * f32::from(r) + 0.7152 * f32::from(g) + 0.0722 * f32::from(b)
}

fn rgba_to_hsla(r: u8, g: u8, b: u8, a: f32) -> (Hsla, bool) {
    let hsla: Hsla = Rgba {
        r: f32::from(r) / 255.0,
        g: f32::from(g) / 255.0,
        b: f32::from(b) / 255.0,
        a: a.clamp(0.0, 1.0),
    }
    .into();
    (hsla, calc_luminance(r, g, b) < 115.0)
}

fn hsl_to_rgb(h_deg: f32, s_pct: f32, l_pct: f32) -> (u8, u8, u8) {
    let h = h_deg.rem_euclid(360.0) / 360.0;
    let s = (s_pct / 100.0).clamp(0.0, 1.0);
    let l = (l_pct / 100.0).clamp(0.0, 1.0);
    if s == 0.0 {
        let v = (l * 255.0).round() as u8;
        return (v, v, v);
    }
    let q = if l < 0.5 {
        l * (1.0 + s)
    } else {
        l + s - l * s
    };
    let p = 2.0 * l - q;
    let hue_to_rgb = |mut t: f32| -> u8 {
        if t < 0.0 {
            t += 1.0;
        }
        if t > 1.0 {
            t -= 1.0;
        }
        let val = if t < 1.0 / 6.0 {
            p + (q - p) * 6.0 * t
        } else if t < 0.5 {
            q
        } else if t < 2.0 / 3.0 {
            p + (q - p) * (2.0 / 3.0 - t) * 6.0
        } else {
            p
        };
        (val.clamp(0.0, 1.0) * 255.0).round() as u8
    };
    (
        hue_to_rgb(h + 1.0 / 3.0),
        hue_to_rgb(h),
        hue_to_rgb(h - 1.0 / 3.0),
    )
}

fn parse_alpha(raw: &str) -> Option<f32> {
    let trimmed = raw.trim();
    if let Some(pct) = trimmed.strip_suffix('%') {
        Some((pct.trim().parse::<f32>().ok()? / 100.0).clamp(0.0, 1.0))
    } else {
        Some(trimmed.parse::<f32>().ok()?.clamp(0.0, 1.0))
    }
}

fn try_parse_hex(rest: &str, short_hex: bool) -> Option<(usize, Hsla, bool)> {
    let hex_len = rest[1..].bytes().take_while(u8::is_ascii_hexdigit).count();
    let next = rest.as_bytes().get(1 + hex_len);
    if next.is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_') {
        return None;
    }
    let digits = &rest[1..1 + hex_len];
    let (r, g, b, a) = match hex_len {
        3 if short_hex => {
            let b = digits.as_bytes();
            let nib = |c: u8| -> Option<u8> { Some((c as char).to_digit(16)? as u8 * 17) };
            (nib(b[0])?, nib(b[1])?, nib(b[2])?, 1.0)
        }
        6 => (
            u8::from_str_radix(&digits[0..2], 16).ok()?,
            u8::from_str_radix(&digits[2..4], 16).ok()?,
            u8::from_str_radix(&digits[4..6], 16).ok()?,
            1.0,
        ),
        8 => (
            u8::from_str_radix(&digits[0..2], 16).ok()?,
            u8::from_str_radix(&digits[2..4], 16).ok()?,
            u8::from_str_radix(&digits[4..6], 16).ok()?,
            f32::from(u8::from_str_radix(&digits[6..8], 16).ok()?) / 255.0,
        ),
        _ => return None,
    };
    let (hsla, is_dark) = rgba_to_hsla(r, g, b, a);
    Some((1 + hex_len, hsla, is_dark))
}

fn parse_func_clean(rest: &str) -> Option<(usize, Hsla, bool)> {
    let prefix = rest.get(..5).or_else(|| rest.get(..4))?;
    let lower = prefix.to_ascii_lowercase();
    let (prefix_len, is_hsl) = if lower.starts_with("rgba(") {
        (5, false)
    } else if lower.starts_with("hsla(") {
        (5, true)
    } else if lower.starts_with("rgb(") {
        (4, false)
    } else if lower.starts_with("hsl(") {
        (4, true)
    } else {
        return None;
    };
    let close = rest[prefix_len..].find(')')?;
    if close > 48 {
        return None;
    }
    let inside = &rest[prefix_len..prefix_len + close];
    let tokens: Vec<&str> = inside
        .split(|c: char| c == ',' || c == '/' || c.is_whitespace())
        .filter(|s| !s.is_empty())
        .collect();
    if tokens.len() != 3 && tokens.len() != 4 {
        return None;
    }
    let a = if tokens.len() == 4 {
        parse_alpha(tokens[3])?
    } else {
        1.0
    };
    let (r, g, b) = if is_hsl {
        let h_raw = tokens[0].trim_end_matches("deg").trim_end_matches('°');
        let h = h_raw.parse::<f32>().ok()?;
        let s = tokens[1].strip_suffix('%')?.parse::<f32>().ok()?;
        let l = tokens[2].strip_suffix('%')?.parse::<f32>().ok()?;
        if !(0.0..=100.0).contains(&s) || !(0.0..=100.0).contains(&l) {
            return None;
        }
        hsl_to_rgb(h, s, l)
    } else {
        let ch = |raw: &str| -> Option<u8> {
            let v = raw.parse::<u16>().ok()?;
            (v <= 255).then_some(v as u8)
        };
        (ch(tokens[0])?, ch(tokens[1])?, ch(tokens[2])?)
    };
    let (hsla, is_dark) = rgba_to_hsla(r, g, b, a);
    Some((prefix_len + close + 1, hsla, is_dark))
}

/// Splits `text` into plain runs and color tokens.
pub(crate) fn split_colors(text: &str, short_hex: bool) -> Vec<ColorSegment<'_>> {
    let mut out = Vec::new();
    let mut cursor = 0;
    let mut idx = 0;
    let bytes = text.as_bytes();
    while idx < bytes.len() {
        let b = bytes[idx];
        let at_word_start = idx == 0 || !bytes[idx - 1].is_ascii_alphanumeric();
        let parsed = if b == b'#' {
            try_parse_hex(&text[idx..], short_hex)
        } else if at_word_start && matches!(b, b'r' | b'R' | b'h' | b'H') {
            parse_func_clean(&text[idx..])
        } else {
            None
        };
        if let Some((len, hsla, is_dark)) = parsed {
            if idx > cursor {
                out.push(ColorSegment::Plain(&text[cursor..idx]));
            }
            out.push(ColorSegment::Color {
                text: &text[idx..idx + len],
                hsla,
                is_dark,
            });
            idx += len;
            cursor = idx;
        } else {
            idx += text[idx..].chars().next().map_or(1, char::len_utf8);
        }
    }
    if cursor < text.len() {
        out.push(ColorSegment::Plain(&text[cursor..]));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_hex_rgb_and_hsl_segments() {
        let segs = split_colors("try #FF0042 and #0f0 and rgb(255, 255, 255)", true);
        assert_eq!(segs.len(), 6);
        assert!(matches!(
            segs[1],
            ColorSegment::Color {
                text: "#FF0042",
                is_dark: true,
                ..
            }
        ));
        assert!(matches!(segs[3], ColorSegment::Color { text: "#0f0", .. }));
        assert!(matches!(
            segs[5],
            ColorSegment::Color {
                text: "rgb(255, 255, 255)",
                is_dark: false,
                ..
            }
        ));

        let no_short = split_colors("short #abc long #aabbcc", false);
        assert_eq!(
            no_short
                .iter()
                .filter(|s| matches!(s, ColorSegment::Color { .. }))
                .count(),
            1
        );
    }
}
