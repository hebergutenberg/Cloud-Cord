//! ClientTheme (`src/plugins/clientTheme`, GPL-3.0-or-later):
//! hex color parsing, contrast checks, presets, and luminance-preserving theme tinting.

pub(crate) const DEFAULT_COLOR: &str = "313338";

pub(crate) const PRESETS: &[(&str, &str)] = &[
    ("Discord Gray", "313338"),
    ("Blurple", "5865F2"),
    ("Onyx", "1E1F22"),
    ("Crimson", "992D22"),
    ("Forest", "1F8B4C"),
    ("Teal", "1ABC9C"),
    ("Gold", "C27C0E"),
    ("Plum", "71368A"),
];

/// Normalizes `#rgb` / `rgb` / `#rrggbb` / `rrggbb` into uppercase 6-digit hex without `#`.
pub(crate) fn normalize_hex(input: &str) -> Option<String> {
    let trimmed = input.trim().trim_start_matches('#');
    if trimmed.len() == 3 && trimmed.chars().all(|c| c.is_ascii_hexdigit()) {
        let mut out = String::with_capacity(6);
        for c in trimmed.chars() {
            let up = c.to_ascii_uppercase();
            out.push(up);
            out.push(up);
        }
        return Some(out);
    }
    if trimmed.len() == 6 && trimmed.chars().all(|c| c.is_ascii_hexdigit()) {
        return Some(trimmed.to_ascii_uppercase());
    }
    None
}

/// Parses normalized hex string into `(r, g, b)` bytes.
pub(crate) fn hex_to_rgb(input: &str) -> Option<[u8; 3]> {
    let hex = normalize_hex(input)?;
    let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
    let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
    let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
    Some([r, g, b])
}

/// Parses normalized hex string into `0xRRGGBB`.
pub(crate) fn hex_to_u32(input: &str) -> Option<u32> {
    let [r, g, b] = hex_to_rgb(input)?;
    Some((u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b))
}

/// Perceived relative luminance (0.0..1.0) per ITU-R BT.709 / sRGB.
pub(crate) fn relative_luminance(rgb: [u8; 3]) -> f32 {
    fn channel(v: u8) -> f32 {
        let s = f32::from(v) / 255.0;
        if s <= 0.04045 {
            s / 12.92
        } else {
            ((s + 0.055) / 1.055).powf(2.4)
        }
    }
    0.2126 * channel(rgb[0]) + 0.7152 * channel(rgb[1]) + 0.0722 * channel(rgb[2])
}

/// Returns whether the picked color is better suited for a light base palette (`true`) or dark (`false`).
pub(crate) fn prefers_light_base(rgb: [u8; 3]) -> bool {
    relative_luminance(rgb) >= 0.35
}

/// Returns a contrast warning message when a chosen tint clashes sharply with the active base polarity.
pub(crate) fn contrast_warning(rgb: [u8; 3], theme_is_light: bool) -> Option<&'static str> {
    let lum = relative_luminance(rgb);
    if !theme_is_light && lum > 0.48 {
        Some("Selected color is very bright and may reduce contrast against light text.")
    } else if theme_is_light && lum < 0.08 {
        Some("Selected color is very dark and may reduce contrast against dark text.")
    } else {
        None
    }
}

/// Converts normalized tint color into packed `u32` (0xRRGGBBFF) mixed into base surfaces.
pub(crate) fn tint_channel_color(base: [f32; 4], tint: [u8; 3], weight: f32) -> [f32; 4] {
    let w = weight.clamp(0.0, 1.0);
    let tr = f32::from(tint[0]) / 255.0;
    let tg = f32::from(tint[1]) / 255.0;
    let tb = f32::from(tint[2]) / 255.0;
    [
        base[0] * (1.0 - w) + tr * w,
        base[1] * (1.0 - w) + tg * w,
        base[2] * (1.0 - w) + tb * w,
        base[3],
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_hex_and_evaluates_contrast_and_mixing() {
        assert_eq!(normalize_hex("#abc"), Some("AABBCC".to_owned()));
        assert_eq!(normalize_hex("5865f2"), Some("5865F2".to_owned()));
        assert_eq!(normalize_hex("zzzzzz"), None);
        assert_eq!(hex_to_u32("#313338"), Some(0x313338));

        assert!(contrast_warning([250, 250, 250], false).is_some());
        assert!(contrast_warning([10, 10, 10], true).is_some());
        assert!(contrast_warning([49, 51, 56], false).is_none());

        let mixed = tint_channel_color([0.0, 0.0, 0.0, 1.0], [255, 0, 128], 0.5);
        assert!((mixed[0] - 0.5).abs() < 1e-4);
        assert!(mixed[1].abs() < 1e-4);
    }
}
