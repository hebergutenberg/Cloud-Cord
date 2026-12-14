//! IrcColors (Vencord `src/plugins/ircColors`, GPL-3.0-or-later):
//! deterministic xxHash64-based username coloring with HSL conversion and DM separation.

/// XXH64 hash (`seed = 0`) over `bytes`, matching `@intrnl/xxhash64`.
pub(crate) fn xxhash64(bytes: &[u8]) -> u64 {
    const P1: u64 = 0x9E37_79B1_85EB_CA87;
    const P2: u64 = 0xC2B2_AE3D_27D4_EB4F;
    const P3: u64 = 0x1656_67B1_9E37_79F9;
    const P4: u64 = 0x85EB_CA77_C2B2_AE63;
    const P5: u64 = 0x27D4_EB2F_1656_67C5;

    let round = |acc: u64, lane: u64| -> u64 {
        acc.wrapping_add(lane.wrapping_mul(P2))
            .rotate_left(31)
            .wrapping_mul(P1)
    };
    let merge_round = |mut acc: u64, val: u64| -> u64 {
        acc ^= round(0, val);
        acc.wrapping_mul(P1).wrapping_add(P4)
    };
    let u64_le = |slice: &[u8]| -> u64 {
        u64::from_le_bytes([
            slice[0], slice[1], slice[2], slice[3], slice[4], slice[5], slice[6], slice[7],
        ])
    };
    let u32_le =
        |slice: &[u8]| -> u32 { u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]) };

    let len = bytes.len();
    let mut pos = 0usize;
    let mut h64: u64 = if len >= 32 {
        let mut v1 = P1.wrapping_add(P2);
        let mut v2 = P2;
        let mut v3 = 0u64;
        let mut v4 = 0u64.wrapping_sub(P1);
        while pos + 32 <= len {
            v1 = round(v1, u64_le(&bytes[pos..pos + 8]));
            v2 = round(v2, u64_le(&bytes[pos + 8..pos + 16]));
            v3 = round(v3, u64_le(&bytes[pos + 16..pos + 24]));
            v4 = round(v4, u64_le(&bytes[pos + 24..pos + 32]));
            pos += 32;
        }
        let mut acc = v1
            .rotate_left(1)
            .wrapping_add(v2.rotate_left(7))
            .wrapping_add(v3.rotate_left(12))
            .wrapping_add(v4.rotate_left(18));
        acc = merge_round(acc, v1);
        acc = merge_round(acc, v2);
        acc = merge_round(acc, v3);
        merge_round(acc, v4)
    } else {
        P5
    };

    h64 = h64.wrapping_add(len as u64);
    while pos + 8 <= len {
        let k1 = round(0, u64_le(&bytes[pos..pos + 8]));
        h64 ^= k1;
        h64 = h64.rotate_left(27).wrapping_mul(P1).wrapping_add(P4);
        pos += 8;
    }
    if pos + 4 <= len {
        h64 ^= u64::from(u32_le(&bytes[pos..pos + 4])).wrapping_mul(P1);
        h64 = h64.rotate_left(23).wrapping_mul(P2).wrapping_add(P3);
        pos += 4;
    }
    while pos < len {
        h64 ^= u64::from(bytes[pos]).wrapping_mul(P5);
        h64 = h64.rotate_left(11).wrapping_mul(P1);
        pos += 1;
    }

    h64 ^= h64 >> 33;
    h64 = h64.wrapping_mul(P2);
    h64 ^= h64 >> 29;
    h64 = h64.wrapping_mul(P3);
    h64 ^= h64 >> 32;
    h64
}

/// Converts `(hue_deg [0, 360), saturation_pct [0, 100], lightness_pct [0, 100])` to `0xRRGGBB`.
pub(crate) fn hsl_to_rgb_u32(hue_deg: f64, saturation_pct: f64, lightness_pct: f64) -> u32 {
    let h = hue_deg.rem_euclid(360.) / 60.;
    let s = (saturation_pct / 100.).clamp(0., 1.);
    let l = (lightness_pct / 100.).clamp(0., 1.);
    let c = (1. - (2. * l - 1.).abs()) * s;
    let x = c * (1. - ((h % 2.) - 1.).abs());
    let (r1, g1, b1) = match h.floor() as u32 {
        0 => (c, x, 0.),
        1 => (x, c, 0.),
        2 => (0., c, x),
        3 => (0., x, c),
        4 => (x, 0., c),
        _ => (c, 0., x),
    };
    let m = l - c / 2.;
    let chan = |v: f64| -> u32 { ((v + m) * 255.).round().clamp(0., 255.) as u32 };
    (chan(r1) << 16) | (chan(g1) << 8) | chan(b1)
}

/// Computes the IRC RGB color (`0xRRGGBB`) for `user_id`, optionally ensuring 70° hue separation in DMs.
pub(crate) fn user_color_rgb(
    user_id: u64,
    current_user_id: Option<u64>,
    seed: &str,
    saturation: f64,
    lightness: f64,
    in_dm: bool,
) -> u32 {
    let input = format!("{user_id}{seed}");
    let hue = (xxhash64(input.as_bytes()) % 360) as u64;
    if in_dm && let Some(me) = current_user_id.filter(|me| *me != user_id) {
        let my_hue = (xxhash64(me.to_string().as_bytes()) % 360) as i64;
        let other_hue = (xxhash64(user_id.to_string().as_bytes()) % 360) as i64;
        let delta = (my_hue - other_hue).abs();
        let diff = delta.min(360 - delta);
        if diff < 70 {
            let shifted = ((other_hue + 180) % 360) as f64;
            return hsl_to_rgb_u32(shifted, 100., lightness);
        }
    }
    hsl_to_rgb_u32(hue as f64, saturation, lightness)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xxhash64_matches_reference_vectors() {
        assert_eq!(xxhash64(b""), 0xEF46_DB37_51D8_E999);
        assert_eq!(xxhash64(b"a"), 0xD24E_C4F1_A98C_6E5B);
        assert_eq!(xxhash64(b"123456789012345678"), 0x2DA8_9568_AC03_0827);
        assert_eq!(
            xxhash64(b"0123456789abcdefghijklmnopqrstuvwxyz"),
            0x6919_6C1B_3AF0_BFF9
        );
    }

    #[test]
    fn hsl_conversion_maps_primaries_and_grays() {
        assert_eq!(hsl_to_rgb_u32(0., 100., 50.), 0xFF0000);
        assert_eq!(hsl_to_rgb_u32(120., 100., 50.), 0x00FF00);
        assert_eq!(hsl_to_rgb_u32(240., 100., 50.), 0x0000FF);
        assert_eq!(hsl_to_rgb_u32(200., 0., 50.), 0x808080);
    }
}
