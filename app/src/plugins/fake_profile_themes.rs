//! FakeProfileThemes (`src/plugins/fakeProfileThemes/index.tsx`, GPL-3.0-or-later):
//! 3y3 unicode tag encoding/decoding of `[#rrggbb,#rrggbb]` profile theme colors inside user bios.

/// Encodes an ASCII string into invisible Unicode Tags block codepoints (`U+E0020..=U+E007E`).
pub(crate) fn encode_3y3(ascii: &str) -> String {
    let mut out = String::new();
    for b in ascii.bytes() {
        if (0x20..=0x7e).contains(&b)
            && let Some(ch) = char::from_u32(0xe0000 + u32::from(b))
        {
            out.push(ch);
        }
    }
    out
}

/// Formats `[#<primary>,<secondary>]` and encodes it as invisible 3y3 tag characters.
pub(crate) fn encode_profile_colors(primary: u32, secondary: u32) -> String {
    let payload = format!(
        "[#{:06x},#{:06x}]",
        primary & 0xff_ffff,
        secondary & 0xff_ffff
    );
    encode_3y3(&payload)
}

/// Decodes any invisible Unicode Tags block sequence (`U+E0020..=U+E007E`) embedded in text.
pub(crate) fn decode_3y3(text: &str) -> String {
    let mut out = String::new();
    for ch in text.chars() {
        let code = ch as u32;
        if (0xe0020..=0xe007e).contains(&code) {
            out.push((code - 0xe0000) as u8 as char);
        }
    }
    out
}

fn parse_hex_color(token: &str) -> Option<u32> {
    let hex = token.trim().trim_start_matches('#');
    if hex.len() != 6 || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    u32::from_str_radix(hex, 16).ok()
}

/// Extracts `[#primary,#secondary]` encoded in 3y3 characters inside `bio` (matching upstream `decodeColor`).
pub(crate) fn decode_bio_colors(bio: &str) -> Option<(u32, u32)> {
    let decoded = decode_3y3(bio);
    if decoded.is_empty() {
        return None;
    }
    let start = decoded.find('[')?;
    let rest = &decoded[start + 1..];
    let end = rest.find(']')?;
    let inside = &rest[..end];
    let mut parts = inside.split(',');
    let primary = parse_hex_color(parts.next()?)?;
    let secondary = match parts.next() {
        Some(second) if !second.trim().is_empty() => parse_hex_color(second).unwrap_or(primary),
        _ => primary,
    };
    Some((primary, secondary))
}

/// Removes any existing 3y3 payload (`U+E0000..=U+E007F`) from a bio string.
pub(crate) fn strip_3y3(bio: &str) -> String {
    bio.chars()
        .filter(|ch| !matches!(*ch as u32, 0xe0000..=0xe007f))
        .collect::<String>()
        .trim_end()
        .to_owned()
}

/// Chooses resolved theme colors according to `nitroFirst`, native `nitro` colors, and decoded 3y3 bio colors.
pub(crate) fn resolve_colors(
    nitro: Option<(u32, u32)>,
    bio_colors: Option<(u32, u32)>,
    nitro_first: bool,
) -> Option<(u32, u32)> {
    if nitro_first {
        nitro.or(bio_colors)
    } else {
        bio_colors.or(nitro)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_decodes_and_arbitrates_profile_colors() {
        let encoded = encode_profile_colors(0x1a2b3c, 0xfe9800);
        assert!(
            encoded
                .chars()
                .all(|c| (0xe0020..=0xe007e).contains(&(c as u32)))
        );
        let bio = format!("Hello world {encoded}");
        assert_eq!(decode_bio_colors(&bio), Some((0x1a2b3c, 0xfe9800)));
        assert_eq!(strip_3y3(&bio), "Hello world");

        let single = encode_3y3("[#abcdef]");
        assert_eq!(decode_bio_colors(&single), Some((0xabcdef, 0xabcdef)));
        assert_eq!(decode_bio_colors("no tags here"), None);

        assert_eq!(
            resolve_colors(Some((1, 2)), Some((3, 4)), true),
            Some((1, 2))
        );
        assert_eq!(
            resolve_colors(Some((1, 2)), Some((3, 4)), false),
            Some((3, 4))
        );
        assert_eq!(resolve_colors(None, Some((3, 4)), true), Some((3, 4)));
    }
}
