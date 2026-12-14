//! Core QR image decoder and Remote Auth helpers for `LoginWithQR`
//! (`Equicord/src/equicordplugins/loginWithQR`).

pub const ID: &str = "LoginWithQR";

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Point2 {
    pub x: f32,
    pub y: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct QrLocation {
    pub top_left: Point2,
    pub top_right: Point2,
    pub bottom_left: Point2,
    pub bottom_right: Point2,
}

#[derive(Clone, Debug, PartialEq)]
pub struct QrDecoded {
    pub data: String,
    pub location: QrLocation,
}

/// Matches Equicord's `^https://discord\.com/ra/([\w-]+)$` against decoded QR payload.
pub fn extract_remote_auth_token(decoded: &str) -> Option<String> {
    let trimmed = decoded.trim();
    let rest = trimmed.strip_prefix("https://discord.com/ra/")?;
    if !rest.is_empty()
        && rest
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        Some(rest.to_owned())
    } else {
        None
    }
}

/// Decodes an encoded image file (PNG/JPEG/WebP/GIF) and extracts a QR payload if present.
pub fn decode_qr_image_bytes(bytes: &[u8]) -> Result<Option<QrDecoded>, String> {
    let dyn_img =
        image::load_from_memory(bytes).map_err(|e| format!("Could not decode image: {e}"))?;
    let w = dyn_img.width();
    let h = dyn_img.height();
    let scaled = if w.max(h) > 1280 {
        let (nw, nh) = if w > h {
            (1280, ((h as u64 * 1280) / w as u64).max(1) as u32)
        } else {
            (((w as u64 * 1280) / h as u64).max(1) as u32, 1280)
        };
        dyn_img.resize(nw, nh, image::imageops::FilterType::Triangle)
    } else {
        dyn_img
    };
    let rgba = scaled.to_rgba8();
    Ok(decode_qr_rgba(rgba.width(), rgba.height(), rgba.as_raw()))
}

/// Decodes a QR code directly from RGBA8 pixel data.
pub fn decode_qr_rgba(width: u32, height: u32, rgba: &[u8]) -> Option<QrDecoded> {
    let w = width as usize;
    let h = height as usize;
    if w < 21 || h < 21 || rgba.len() < w * h * 4 {
        return None;
    }

    let mut luma = Vec::with_capacity(w * h);
    for px in rgba.as_chunks::<4>().0.iter().take(w * h) {
        let a = u16::from(px[3]);
        let y = (77 * u16::from(px[0]) + 150 * u16::from(px[1]) + 29 * u16::from(px[2])) >> 8;
        // Composite over white so transparent PNG backgrounds stay bright.
        let composited = ((y * a + 255 * (255 - a)) / 255) as u8;
        luma.push(composited);
    }

    let otsu = binarize_otsu(&luma);
    if let Some(res) = try_decode_binary(w, h, &otsu) {
        return Some(res);
    }

    let adaptive = binarize_adaptive(&luma, w, h);
    if let Some(res) = try_decode_binary(w, h, &adaptive) {
        return Some(res);
    }

    let inverted_otsu: Vec<u8> = otsu.iter().map(|&b| b ^ 1).collect();
    if let Some(res) = try_decode_binary(w, h, &inverted_otsu) {
        return Some(res);
    }

    let inverted_adaptive: Vec<u8> = adaptive.iter().map(|&b| b ^ 1).collect();
    try_decode_binary(w, h, &inverted_adaptive)
}

fn binarize_otsu(luma: &[u8]) -> Vec<u8> {
    let mut hist = [0u64; 256];
    for &v in luma {
        hist[v as usize] += 1;
    }
    let total = luma.len() as f64;
    let mut sum = 0.0f64;
    for (i, &c) in hist.iter().enumerate() {
        sum += i as f64 * c as f64;
    }
    let mut sum_b = 0.0f64;
    let mut w_b = 0.0f64;
    let mut max_var = -1.0f64;
    let mut thresh = 127u8;
    for (i, &c) in hist.iter().enumerate() {
        w_b += c as f64;
        if w_b == 0.0 {
            continue;
        }
        let w_f = total - w_b;
        if w_f == 0.0 {
            break;
        }
        sum_b += i as f64 * c as f64;
        let m_b = sum_b / w_b;
        let m_f = (sum - sum_b) / w_f;
        let diff = m_b - m_f;
        let between = w_b * w_f * diff * diff;
        if between > max_var {
            max_var = between;
            thresh = i as u8;
        }
    }
    luma.iter().map(|&v| u8::from(v <= thresh)).collect()
}

fn binarize_adaptive(luma: &[u8], w: usize, h: usize) -> Vec<u8> {
    let mut integral = vec![0u64; (w + 1) * (h + 1)];
    for y in 0..h {
        let mut row_sum = 0u64;
        for x in 0..w {
            row_sum += u64::from(luma[y * w + x]);
            integral[(y + 1) * (w + 1) + (x + 1)] = integral[y * (w + 1) + (x + 1)] + row_sum;
        }
    }
    let half = (w.min(h) / 16).clamp(8, 28);
    let mut out = Vec::with_capacity(w * h);
    for y in 0..h {
        let y0 = y.saturating_sub(half);
        let y1 = (y + half + 1).min(h);
        for x in 0..w {
            let x0 = x.saturating_sub(half);
            let x1 = (x + half + 1).min(w);
            let area = ((y1 - y0) * (x1 - x0)) as u64;
            let sum = integral[y1 * (w + 1) + x1] + integral[y0 * (w + 1) + x0]
                - integral[y0 * (w + 1) + x1]
                - integral[y1 * (w + 1) + x0];
            let mean = (sum / area.max(1)) as u8;
            out.push(u8::from(u16::from(luma[y * w + x]) + 8 <= u16::from(mean)));
        }
    }
    out
}

#[derive(Clone, Debug)]
struct FinderCluster {
    cx: f32,
    cy: f32,
    mod_size: f32,
    hits: u32,
}

fn check_ratio_11311(counts: &[u32; 5]) -> Option<f32> {
    let total: u32 = counts.iter().sum();
    if total < 7 {
        return None;
    }
    let m = total as f32 / 7.0;
    let tol = m * 0.6;
    if (counts[0] as f32 - m).abs() < tol
        && (counts[1] as f32 - m).abs() < tol
        && (counts[2] as f32 - 3.0 * m).abs() < 3.0 * tol
        && (counts[3] as f32 - m).abs() < tol
        && (counts[4] as f32 - m).abs() < tol
    {
        Some(m)
    } else {
        None
    }
}

fn verify_vertical(
    bin: &[u8],
    w: usize,
    h: usize,
    cx: usize,
    y_mid: usize,
    m_est: f32,
) -> Option<(f32, f32)> {
    let px = bin[y_mid * w + cx];
    if px != 1 {
        return None;
    }
    let mut c2 = 1u32;
    let mut y = y_mid;
    while y > 0 && bin[(y - 1) * w + cx] == 1 {
        y -= 1;
        c2 += 1;
    }
    let top_inner = y;
    let mut c1 = 0u32;
    while y > 0 && bin[(y - 1) * w + cx] == 0 {
        y -= 1;
        c1 += 1;
    }
    let mut c0 = 0u32;
    while y > 0 && bin[(y - 1) * w + cx] == 1 {
        y -= 1;
        c0 += 1;
    }
    let mut yd = y_mid;
    while yd + 1 < h && bin[(yd + 1) * w + cx] == 1 {
        yd += 1;
        c2 += 1;
    }
    let bot_inner = yd + 1;
    let mut c3 = 0u32;
    while yd + 1 < h && bin[(yd + 1) * w + cx] == 0 {
        yd += 1;
        c3 += 1;
    }
    let mut c4 = 0u32;
    while yd + 1 < h && bin[(yd + 1) * w + cx] == 1 {
        yd += 1;
        c4 += 1;
    }
    if c0 == 0 || c1 == 0 || c3 == 0 || c4 == 0 {
        return None;
    }
    let mv = check_ratio_11311(&[c0, c1, c2, c3, c4])?;
    if (mv - m_est).abs() > m_est * 0.7 {
        return None;
    }
    let cy = (top_inner + bot_inner) as f32 * 0.5;
    Some((cy, (m_est + mv) * 0.5))
}

fn verify_horizontal_at(bin: &[u8], w: usize, x_mid: usize, y: usize, m_est: f32) -> Option<f32> {
    if bin[y * w + x_mid] != 1 {
        return None;
    }
    let mut c2 = 1u32;
    let mut xl = x_mid;
    while xl > 0 && bin[y * w + xl - 1] == 1 {
        xl -= 1;
        c2 += 1;
    }
    let mut c1 = 0u32;
    while xl > 0 && bin[y * w + xl - 1] == 0 {
        xl -= 1;
        c1 += 1;
    }
    let mut c0 = 0u32;
    while xl > 0 && bin[y * w + xl - 1] == 1 {
        xl -= 1;
        c0 += 1;
    }
    let mut xr = x_mid;
    while xr + 1 < w && bin[y * w + xr + 1] == 1 {
        xr += 1;
        c2 += 1;
    }
    let mut c3 = 0u32;
    while xr + 1 < w && bin[y * w + xr + 1] == 0 {
        xr += 1;
        c3 += 1;
    }
    let mut c4 = 0u32;
    while xr + 1 < w && bin[y * w + xr + 1] == 1 {
        xr += 1;
        c4 += 1;
    }
    if c0 == 0 || c1 == 0 || c3 == 0 || c4 == 0 {
        return None;
    }
    let mh = check_ratio_11311(&[c0, c1, c2, c3, c4])?;
    if (mh - m_est).abs() <= m_est * 0.7 {
        Some(
            (xl as f32
                + c0 as f32
                + c1 as f32
                + (xr - (xl + c0 as usize + c1 as usize) + 1 - c3 as usize - c4 as usize) as f32)
                + mh * 0.0,
        )
    } else {
        None
    }
}

fn refine_cx_at(bin: &[u8], w: usize, x_mid: usize, y: usize, m_est: f32) -> Option<f32> {
    let _ = verify_horizontal_at(bin, w, x_mid, y, m_est)?;
    let mut xl = x_mid;
    while xl > 0 && bin[y * w + xl - 1] == 1 {
        xl -= 1;
    }
    let mut xr = x_mid;
    while xr + 1 < w && bin[y * w + xr + 1] == 1 {
        xr += 1;
    }
    Some((xl + xr + 1) as f32 * 0.5)
}

fn find_finder_clusters(bin: &[u8], w: usize, h: usize) -> Vec<FinderCluster> {
    let mut clusters: Vec<FinderCluster> = Vec::new();
    let row_step = if h > 500 { 2 } else { 1 };
    for y in (0..h).step_by(row_step) {
        let mut counts = [0u32; 5];
        let mut idx = 0usize;
        let row = &bin[y * w..(y + 1) * w];
        for (x, &pix) in row.iter().enumerate() {
            if pix == 1 {
                if idx == 1 || idx == 3 {
                    idx += 1;
                }
                counts[idx] += 1;
            } else {
                if idx == 0 || idx == 2 {
                    idx += 1;
                    counts[idx] = 1;
                } else if idx == 4 {
                    if let Some(mh) = check_ratio_11311(&counts) {
                        let cx_f =
                            x as f32 - (counts[4] + counts[3]) as f32 - counts[2] as f32 * 0.5;
                        let cx = (cx_f as usize).min(w - 1);
                        if let Some((cy, mod_size)) = verify_vertical(bin, w, h, cx, y, mh)
                            && let Some(cx_ref) =
                                refine_cx_at(bin, w, cx, (cy as usize).min(h - 1), mod_size)
                        {
                            add_cluster(&mut clusters, cx_ref, cy, mod_size);
                        }
                    }
                    counts = [counts[2], counts[3], counts[4], 1, 0];
                    idx = 3;
                } else {
                    counts[idx] += 1;
                }
            }
        }
        if idx == 4
            && let Some(mh) = check_ratio_11311(&counts)
        {
            let cx_f = w as f32 - (counts[4] + counts[3]) as f32 - counts[2] as f32 * 0.5;
            let cx = (cx_f as usize).min(w - 1);
            if let Some((cy, mod_size)) = verify_vertical(bin, w, h, cx, y, mh)
                && let Some(cx_ref) = refine_cx_at(bin, w, cx, (cy as usize).min(h - 1), mod_size)
            {
                add_cluster(&mut clusters, cx_ref, cy, mod_size);
            }
        }
    }
    clusters.sort_by_key(|a| std::cmp::Reverse(a.hits));
    clusters
}

fn add_cluster(clusters: &mut Vec<FinderCluster>, cx: f32, cy: f32, mod_size: f32) {
    for c in clusters.iter_mut() {
        let d = ((c.cx - cx).powi(2) + (c.cy - cy).powi(2)).sqrt();
        if d <= mod_size * 2.5 && (c.mod_size - mod_size).abs() <= mod_size.max(1.0) * 0.5 {
            let n = c.hits as f32;
            c.cx = (c.cx * n + cx) / (n + 1.0);
            c.cy = (c.cy * n + cy) / (n + 1.0);
            c.mod_size = (c.mod_size * n + mod_size) / (n + 1.0);
            c.hits += 1;
            return;
        }
    }
    clusters.push(FinderCluster {
        cx,
        cy,
        mod_size,
        hits: 1,
    });
}

fn dist2(a: &FinderCluster, b: &FinderCluster) -> f32 {
    ((a.cx - b.cx).powi(2) + (a.cy - b.cy).powi(2)).sqrt()
}

fn orient_triple(
    a: &FinderCluster,
    b: &FinderCluster,
    c: &FinderCluster,
) -> Option<(FinderCluster, FinderCluster, FinderCluster)> {
    let dab = dist2(a, b);
    let dbc = dist2(b, c);
    let dca = dist2(c, a);
    let (tl, p1, p2, d1, d2, hyp) = if dab >= dbc && dab >= dca {
        (c.clone(), a.clone(), b.clone(), dca, dbc, dab)
    } else if dbc >= dab && dbc >= dca {
        (a.clone(), b.clone(), c.clone(), dab, dca, dbc)
    } else {
        (b.clone(), a.clone(), c.clone(), dab, dbc, dca)
    };
    if d1 < 7.0 || d2 < 7.0 {
        return None;
    }
    let ratio = d1 / d2;
    if !(0.6..=1.65).contains(&ratio) {
        return None;
    }
    let cos_angle = (d1 * d1 + d2 * d2 - hyp * hyp) / (2.0 * d1 * d2);
    if cos_angle.abs() > 0.38 {
        return None;
    }
    let cross = (p1.cx - tl.cx) * (p2.cy - tl.cy) - (p1.cy - tl.cy) * (p2.cx - tl.cx);
    if cross >= 0.0 {
        Some((tl, p1, p2))
    } else {
        Some((tl, p2, p1))
    }
}

fn try_decode_binary(w: usize, h: usize, bin: &[u8]) -> Option<QrDecoded> {
    let clusters = find_finder_clusters(bin, w, h);
    if clusters.len() < 3 {
        return None;
    }
    let top = clusters.len().min(10);
    for i in 0..top {
        for j in (i + 1)..top {
            for k in (j + 1)..top {
                if let Some((tl, tr, bl)) = orient_triple(&clusters[i], &clusters[j], &clusters[k])
                    && let Some(res) = decode_from_finders(bin, w, h, &tl, &tr, &bl)
                {
                    return Some(res);
                }
            }
        }
    }
    None
}

fn decode_from_finders(
    bin: &[u8],
    w: usize,
    h: usize,
    tl: &FinderCluster,
    tr: &FinderCluster,
    bl: &FinderCluster,
) -> Option<QrDecoded> {
    let mod_size = (tl.mod_size + tr.mod_size + bl.mod_size) / 3.0;
    let dist_top = dist2(tl, tr);
    let dist_left = dist2(tl, bl);
    let dim_est = (((dist_top + dist_left) / (2.0 * mod_size)).round() as isize) + 7;
    let v_est = (((dim_est - 17) as f32) / 4.0).round().clamp(1.0, 12.0) as usize;

    let mut candidate_versions = Vec::with_capacity(3);
    for dv in [0isize, -1, 1, -2, 2] {
        let v = v_est as isize + dv;
        if (1..=12).contains(&v) && !candidate_versions.contains(&(v as usize)) {
            candidate_versions.push(v as usize);
        }
    }

    for version in candidate_versions {
        let dim = 4 * version + 17;
        let span = (dim - 7) as f32;
        let ux = (tr.cx - tl.cx) / span;
        let uy = (tr.cy - tl.cy) / span;
        let vx = (bl.cx - tl.cx) / span;
        let vy = (bl.cy - tl.cy) / span;

        let map_pt = |mx: f32, my: f32| -> Point2 {
            let dx = mx - 3.5;
            let dy = my - 3.5;
            Point2 {
                x: tl.cx + dx * ux + dy * vx,
                y: tl.cy + dx * uy + dy * vy,
            }
        };

        let mut grid = vec![0u8; dim * dim];
        for r in 0..dim {
            for c in 0..dim {
                let p = map_pt(c as f32 + 0.5, r as f32 + 0.5);
                let px = (p.x.round() as isize).clamp(0, w as isize - 1) as usize;
                let py = (p.y.round() as isize).clamp(0, h as isize - 1) as usize;
                grid[r * dim + c] = bin[py * w + px];
            }
        }

        if let Some(text) = decode_grid(version, &grid) {
            return Some(QrDecoded {
                data: text,
                location: QrLocation {
                    top_left: map_pt(0.0, 0.0),
                    top_right: map_pt(dim as f32, 0.0),
                    bottom_left: map_pt(0.0, dim as f32),
                    bottom_right: map_pt(dim as f32, dim as f32),
                },
            });
        }
    }
    None
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EcLevel {
    L,
    M,
    Q,
    H,
}

/// Canonical 32 valid masked 15-bit format words: `(masked_word, ec_level, mask_id)`.
fn valid_format_words() -> [(u16, EcLevel, u8); 32] {
    let mut table = [(0u16, EcLevel::M, 0u8); 32];
    let ec_codes = [
        (0b01u16, EcLevel::L),
        (0b00u16, EcLevel::M),
        (0b11u16, EcLevel::Q),
        (0b10u16, EcLevel::H),
    ];
    let mut idx = 0;
    for &(ec_bits, ec_lvl) in &ec_codes {
        for mask in 0u8..8 {
            let data = (ec_bits << 3) | u16::from(mask);
            let mut rem = data << 10;
            for bit in (10..=14).rev() {
                if (rem & (1 << bit)) != 0 {
                    rem ^= 0x537 << (bit - 10);
                }
            }
            let raw = (data << 10) | (rem & 0x3FF);
            table[idx] = (raw ^ 0x5412, ec_lvl, mask);
            idx += 1;
        }
    }
    table
}

fn read_format_info(dim: usize, grid: &[u8]) -> Option<(EcLevel, u8)> {
    let copy1_coords = [
        (8, 0),
        (8, 1),
        (8, 2),
        (8, 3),
        (8, 4),
        (8, 5),
        (8, 7),
        (8, 8),
        (7, 8),
        (5, 8),
        (4, 8),
        (3, 8),
        (2, 8),
        (1, 8),
        (0, 8),
    ];
    let mut f1 = 0u16;
    for &(r, c) in &copy1_coords {
        f1 = (f1 << 1) | u16::from(grid[r * dim + c]);
    }

    let mut f2 = 0u16;
    for r in (dim - 7..dim).rev() {
        f2 = (f2 << 1) | u16::from(grid[r * dim + 8]);
    }
    for c in (dim - 8)..dim {
        f2 = (f2 << 1) | u16::from(grid[8 * dim + c]);
    }

    let valid = valid_format_words();
    let mut best: Option<(u32, EcLevel, u8)> = None;
    for &(word, ec, mask) in &valid {
        let d1 = (word ^ f1).count_ones();
        let d2 = (word ^ f2).count_ones();
        let d = d1.min(d2);
        if d <= 3 && best.is_none_or(|(bd, _, _)| d < bd) {
            best = Some((d, ec, mask));
        }
    }
    best.map(|(_, ec, mask)| (ec, mask))
}

fn mask_bit(mask: u8, r: usize, c: usize) -> bool {
    match mask {
        0 => (r + c).is_multiple_of(2),
        1 => r.is_multiple_of(2),
        2 => c.is_multiple_of(3),
        3 => (r + c).is_multiple_of(3),
        4 => ((r / 2) + (c / 3)).is_multiple_of(2),
        5 => ((r * c) % 2) + ((r * c) % 3) == 0,
        6 => (((r * c) % 2) + ((r * c) % 3)).is_multiple_of(2),
        _ => (((r + c) % 2) + ((r * c) % 3)).is_multiple_of(2),
    }
}

fn alignment_centers(version: usize) -> &'static [usize] {
    match version {
        1 => &[],
        2 => &[6, 18],
        3 => &[6, 22],
        4 => &[6, 26],
        5 => &[6, 30],
        6 => &[6, 34],
        7 => &[6, 22, 38],
        8 => &[6, 24, 42],
        9 => &[6, 26, 46],
        10 => &[6, 28, 50],
        11 => &[6, 30, 54],
        12 => &[6, 32, 58],
        _ => &[],
    }
}

fn build_function_mask(version: usize, dim: usize) -> Vec<bool> {
    let mut fun = vec![false; dim * dim];
    for r in 0..dim {
        for c in 0..dim {
            if (r <= 8 && c <= 8)
                || (r <= 8 && c >= dim - 8)
                || (r >= dim - 8 && c <= 8)
                || r == 6
                || c == 6
                || (version >= 7
                    && ((r <= 5 && (dim - 11..=dim - 9).contains(&c))
                        || (c <= 5 && (dim - 11..=dim - 9).contains(&r))))
            {
                fun[r * dim + c] = true;
            }
        }
    }
    let centers = alignment_centers(version);
    for &ar in centers {
        for &ac in centers {
            let overlaps_finder =
                (ar <= 8 && ac <= 8) || (ar <= 8 && ac >= dim - 8) || (ar >= dim - 8 && ac <= 8);
            if overlaps_finder {
                continue;
            }
            for dr in ar.saturating_sub(2)..=(ar + 2).min(dim - 1) {
                for dc in ac.saturating_sub(2)..=(ac + 2).min(dim - 1) {
                    fun[dr * dim + dc] = true;
                }
            }
        }
    }
    fun
}

#[derive(Clone, Copy)]
struct EcBlockSpec {
    total_cws: usize,
    ec_per_block: usize,
    g1_blocks: usize,
    g1_data: usize,
    g2_blocks: usize,
    g2_data: usize,
}

fn ec_spec(version: usize, ec: EcLevel) -> Option<EcBlockSpec> {
    use EcLevel::{H, L, M, Q};
    let s = match (version, ec) {
        (1, L) => EcBlockSpec {
            total_cws: 26,
            ec_per_block: 7,
            g1_blocks: 1,
            g1_data: 19,
            g2_blocks: 0,
            g2_data: 0,
        },
        (1, M) => EcBlockSpec {
            total_cws: 26,
            ec_per_block: 10,
            g1_blocks: 1,
            g1_data: 16,
            g2_blocks: 0,
            g2_data: 0,
        },
        (1, Q) => EcBlockSpec {
            total_cws: 26,
            ec_per_block: 13,
            g1_blocks: 1,
            g1_data: 13,
            g2_blocks: 0,
            g2_data: 0,
        },
        (1, H) => EcBlockSpec {
            total_cws: 26,
            ec_per_block: 17,
            g1_blocks: 1,
            g1_data: 9,
            g2_blocks: 0,
            g2_data: 0,
        },

        (2, L) => EcBlockSpec {
            total_cws: 44,
            ec_per_block: 10,
            g1_blocks: 1,
            g1_data: 34,
            g2_blocks: 0,
            g2_data: 0,
        },
        (2, M) => EcBlockSpec {
            total_cws: 44,
            ec_per_block: 16,
            g1_blocks: 1,
            g1_data: 28,
            g2_blocks: 0,
            g2_data: 0,
        },
        (2, Q) => EcBlockSpec {
            total_cws: 44,
            ec_per_block: 22,
            g1_blocks: 1,
            g1_data: 22,
            g2_blocks: 0,
            g2_data: 0,
        },
        (2, H) => EcBlockSpec {
            total_cws: 44,
            ec_per_block: 28,
            g1_blocks: 1,
            g1_data: 16,
            g2_blocks: 0,
            g2_data: 0,
        },

        (3, L) => EcBlockSpec {
            total_cws: 70,
            ec_per_block: 15,
            g1_blocks: 1,
            g1_data: 55,
            g2_blocks: 0,
            g2_data: 0,
        },
        (3, M) => EcBlockSpec {
            total_cws: 70,
            ec_per_block: 26,
            g1_blocks: 1,
            g1_data: 44,
            g2_blocks: 0,
            g2_data: 0,
        },
        (3, Q) => EcBlockSpec {
            total_cws: 70,
            ec_per_block: 18,
            g1_blocks: 2,
            g1_data: 17,
            g2_blocks: 0,
            g2_data: 0,
        },
        (3, H) => EcBlockSpec {
            total_cws: 70,
            ec_per_block: 22,
            g1_blocks: 2,
            g1_data: 13,
            g2_blocks: 0,
            g2_data: 0,
        },

        (4, L) => EcBlockSpec {
            total_cws: 100,
            ec_per_block: 20,
            g1_blocks: 1,
            g1_data: 80,
            g2_blocks: 0,
            g2_data: 0,
        },
        (4, M) => EcBlockSpec {
            total_cws: 100,
            ec_per_block: 18,
            g1_blocks: 2,
            g1_data: 32,
            g2_blocks: 0,
            g2_data: 0,
        },
        (4, Q) => EcBlockSpec {
            total_cws: 100,
            ec_per_block: 26,
            g1_blocks: 2,
            g1_data: 24,
            g2_blocks: 0,
            g2_data: 0,
        },
        (4, H) => EcBlockSpec {
            total_cws: 100,
            ec_per_block: 16,
            g1_blocks: 4,
            g1_data: 9,
            g2_blocks: 0,
            g2_data: 0,
        },

        (5, L) => EcBlockSpec {
            total_cws: 134,
            ec_per_block: 26,
            g1_blocks: 1,
            g1_data: 108,
            g2_blocks: 0,
            g2_data: 0,
        },
        (5, M) => EcBlockSpec {
            total_cws: 134,
            ec_per_block: 24,
            g1_blocks: 2,
            g1_data: 43,
            g2_blocks: 0,
            g2_data: 0,
        },
        (5, Q) => EcBlockSpec {
            total_cws: 134,
            ec_per_block: 18,
            g1_blocks: 2,
            g1_data: 15,
            g2_blocks: 2,
            g2_data: 16,
        },
        (5, H) => EcBlockSpec {
            total_cws: 134,
            ec_per_block: 22,
            g1_blocks: 2,
            g1_data: 11,
            g2_blocks: 2,
            g2_data: 12,
        },

        (6, L) => EcBlockSpec {
            total_cws: 172,
            ec_per_block: 18,
            g1_blocks: 2,
            g1_data: 68,
            g2_blocks: 0,
            g2_data: 0,
        },
        (6, M) => EcBlockSpec {
            total_cws: 172,
            ec_per_block: 16,
            g1_blocks: 4,
            g1_data: 27,
            g2_blocks: 0,
            g2_data: 0,
        },
        (6, Q) => EcBlockSpec {
            total_cws: 172,
            ec_per_block: 24,
            g1_blocks: 4,
            g1_data: 19,
            g2_blocks: 0,
            g2_data: 0,
        },
        (6, H) => EcBlockSpec {
            total_cws: 172,
            ec_per_block: 28,
            g1_blocks: 4,
            g1_data: 15,
            g2_blocks: 0,
            g2_data: 0,
        },

        (7, L) => EcBlockSpec {
            total_cws: 196,
            ec_per_block: 20,
            g1_blocks: 2,
            g1_data: 78,
            g2_blocks: 0,
            g2_data: 0,
        },
        (7, M) => EcBlockSpec {
            total_cws: 196,
            ec_per_block: 18,
            g1_blocks: 4,
            g1_data: 31,
            g2_blocks: 0,
            g2_data: 0,
        },
        (7, Q) => EcBlockSpec {
            total_cws: 196,
            ec_per_block: 18,
            g1_blocks: 2,
            g1_data: 14,
            g2_blocks: 4,
            g2_data: 15,
        },
        (7, H) => EcBlockSpec {
            total_cws: 196,
            ec_per_block: 26,
            g1_blocks: 4,
            g1_data: 13,
            g2_blocks: 1,
            g2_data: 14,
        },

        (8, L) => EcBlockSpec {
            total_cws: 242,
            ec_per_block: 24,
            g1_blocks: 2,
            g1_data: 97,
            g2_blocks: 0,
            g2_data: 0,
        },
        (8, M) => EcBlockSpec {
            total_cws: 242,
            ec_per_block: 22,
            g1_blocks: 2,
            g1_data: 38,
            g2_blocks: 2,
            g2_data: 39,
        },
        (8, Q) => EcBlockSpec {
            total_cws: 242,
            ec_per_block: 22,
            g1_blocks: 4,
            g1_data: 18,
            g2_blocks: 2,
            g2_data: 19,
        },
        (8, H) => EcBlockSpec {
            total_cws: 242,
            ec_per_block: 26,
            g1_blocks: 4,
            g1_data: 14,
            g2_blocks: 2,
            g2_data: 15,
        },

        (9, L) => EcBlockSpec {
            total_cws: 292,
            ec_per_block: 30,
            g1_blocks: 2,
            g1_data: 116,
            g2_blocks: 0,
            g2_data: 0,
        },
        (9, M) => EcBlockSpec {
            total_cws: 292,
            ec_per_block: 22,
            g1_blocks: 3,
            g1_data: 36,
            g2_blocks: 2,
            g2_data: 37,
        },
        (9, Q) => EcBlockSpec {
            total_cws: 292,
            ec_per_block: 20,
            g1_blocks: 4,
            g1_data: 16,
            g2_blocks: 4,
            g2_data: 17,
        },
        (9, H) => EcBlockSpec {
            total_cws: 292,
            ec_per_block: 24,
            g1_blocks: 4,
            g1_data: 12,
            g2_blocks: 4,
            g2_data: 13,
        },

        (10, L) => EcBlockSpec {
            total_cws: 346,
            ec_per_block: 18,
            g1_blocks: 2,
            g1_data: 68,
            g2_blocks: 2,
            g2_data: 69,
        },
        (10, M) => EcBlockSpec {
            total_cws: 346,
            ec_per_block: 26,
            g1_blocks: 4,
            g1_data: 43,
            g2_blocks: 1,
            g2_data: 44,
        },
        (10, Q) => EcBlockSpec {
            total_cws: 346,
            ec_per_block: 24,
            g1_blocks: 6,
            g1_data: 19,
            g2_blocks: 2,
            g2_data: 20,
        },
        (10, H) => EcBlockSpec {
            total_cws: 346,
            ec_per_block: 28,
            g1_blocks: 6,
            g1_data: 15,
            g2_blocks: 2,
            g2_data: 16,
        },

        (11, L) => EcBlockSpec {
            total_cws: 404,
            ec_per_block: 20,
            g1_blocks: 4,
            g1_data: 81,
            g2_blocks: 0,
            g2_data: 0,
        },
        (11, M) => EcBlockSpec {
            total_cws: 404,
            ec_per_block: 30,
            g1_blocks: 1,
            g1_data: 50,
            g2_blocks: 4,
            g2_data: 51,
        },
        (11, Q) => EcBlockSpec {
            total_cws: 404,
            ec_per_block: 28,
            g1_blocks: 4,
            g1_data: 22,
            g2_blocks: 4,
            g2_data: 23,
        },
        (11, H) => EcBlockSpec {
            total_cws: 404,
            ec_per_block: 24,
            g1_blocks: 3,
            g1_data: 12,
            g2_blocks: 8,
            g2_data: 13,
        },

        (12, L) => EcBlockSpec {
            total_cws: 466,
            ec_per_block: 24,
            g1_blocks: 2,
            g1_data: 92,
            g2_blocks: 2,
            g2_data: 93,
        },
        (12, M) => EcBlockSpec {
            total_cws: 466,
            ec_per_block: 22,
            g1_blocks: 6,
            g1_data: 36,
            g2_blocks: 2,
            g2_data: 37,
        },
        (12, Q) => EcBlockSpec {
            total_cws: 466,
            ec_per_block: 26,
            g1_blocks: 4,
            g1_data: 20,
            g2_blocks: 6,
            g2_data: 21,
        },
        (12, H) => EcBlockSpec {
            total_cws: 466,
            ec_per_block: 28,
            g1_blocks: 7,
            g1_data: 14,
            g2_blocks: 4,
            g2_data: 15,
        },
        _ => return None,
    };
    Some(s)
}

fn gf_tables() -> ([u8; 512], [u8; 256]) {
    let mut exp = [0u8; 512];
    let mut log = [0u8; 256];
    let mut x = 1u16;
    for i in 0..255 {
        exp[i] = x as u8;
        exp[i + 255] = x as u8;
        log[x as usize] = i as u8;
        x <<= 1;
        if x & 0x100 != 0 {
            x ^= 0x11d;
        }
    }
    (exp, log)
}

fn gf_mul(a: u8, b: u8, exp: &[u8; 512], log: &[u8; 256]) -> u8 {
    if a == 0 || b == 0 {
        0
    } else {
        exp[usize::from(log[usize::from(a)]) + usize::from(log[usize::from(b)])]
    }
}

fn gf_div(a: u8, b: u8, exp: &[u8; 512], log: &[u8; 256]) -> u8 {
    if a == 0 {
        return 0;
    }
    let idx = usize::from(log[usize::from(a)]) + 255 - usize::from(log[usize::from(b)]);
    exp[idx]
}

fn rs_correct(codewords: &mut [u8], data_len: usize) -> bool {
    let ec_len = codewords.len().saturating_sub(data_len);
    if ec_len == 0 {
        return true;
    }
    let (exp, log) = gf_tables();
    let n = codewords.len();

    let mut syndromes = vec![0u8; ec_len];
    let mut has_error = false;
    for (i, syn) in syndromes.iter_mut().enumerate() {
        let mut val = 0u8;
        let root = exp[i];
        for &cw in codewords.iter() {
            val = gf_mul(val, root, &exp, &log) ^ cw;
        }
        *syn = val;
        if val != 0 {
            has_error = true;
        }
    }
    if !has_error {
        return true;
    }

    // Berlekamp-Massey for error locator polynomial sigma(x).
    let mut err_loc = vec![1u8];
    let mut old_loc = vec![1u8];
    for i in 0..ec_len {
        let mut delta = syndromes[i];
        for j in 1..err_loc.len() {
            delta ^= gf_mul(err_loc[j], syndromes[i - j], &exp, &log);
        }
        old_loc.insert(0, 0);
        if delta != 0 {
            if old_loc.len() > err_loc.len() {
                let mut new_loc = old_loc
                    .iter()
                    .map(|&v| gf_mul(v, delta, &exp, &log))
                    .collect::<Vec<_>>();
                let inv_delta = gf_div(1, delta, &exp, &log);
                old_loc = err_loc
                    .iter()
                    .map(|&v| gf_mul(v, inv_delta, &exp, &log))
                    .collect();
                err_loc = std::mem::take(&mut new_loc);
            }
            let scale = delta;
            for (a, &b) in err_loc.iter_mut().zip(old_loc.iter()) {
                *a ^= gf_mul(b, scale, &exp, &log);
            }
        }
    }
    let errs = err_loc.len().saturating_sub(1);
    if errs * 2 > ec_len {
        return false;
    }

    // Chien search for error positions.
    let mut err_pos = Vec::new();
    for pos in 0..n {
        let x_inv = exp[(255 - ((n - 1 - pos) % 255)) % 255];
        let mut eval = 0u8;
        let mut x_pow = 1u8;
        for &coeff in &err_loc {
            eval ^= gf_mul(coeff, x_pow, &exp, &log);
            x_pow = gf_mul(x_pow, x_inv, &exp, &log);
        }
        if eval == 0 {
            err_pos.push(pos);
        }
    }
    if err_pos.len() != errs {
        return false;
    }

    // Error evaluator omega(x) = (syndromes * err_loc) mod x^ec_len.
    let mut omega = vec![0u8; ec_len];
    for (i, &s) in syndromes.iter().enumerate() {
        for (j, &l) in err_loc.iter().enumerate() {
            if i + j < ec_len {
                omega[i + j] ^= gf_mul(s, l, &exp, &log);
            }
        }
    }

    // Forney algorithm.
    for &pos in &err_pos {
        let power = n - 1 - pos;
        let x = exp[power % 255];
        let x_inv = exp[(255 - (power % 255)) % 255];
        let mut num = 0u8;
        let mut xi_pow = 1u8;
        for &w in &omega {
            num ^= gf_mul(w, xi_pow, &exp, &log);
            xi_pow = gf_mul(xi_pow, x_inv, &exp, &log);
        }
        let mut denom = 0u8;
        let mut j = 1usize;
        while j < err_loc.len() {
            let term = gf_mul(
                err_loc[j],
                exp[(usize::from(log[usize::from(x_inv)]) * (j - 1)) % 255],
                &exp,
                &log,
            );
            denom ^= term;
            j += 2;
        }
        if denom == 0 {
            return false;
        }
        let mag = gf_mul(x, gf_div(num, denom, &exp, &log), &exp, &log);
        codewords[pos] ^= mag;
    }
    true
}

fn decode_grid(version: usize, grid: &[u8]) -> Option<String> {
    let dim = 4 * version + 17;
    if grid.len() != dim * dim {
        return None;
    }
    let (ec, mask) = read_format_info(dim, grid)?;
    let spec = ec_spec(version, ec)?;
    let fun = build_function_mask(version, dim);

    let mut raw = Vec::with_capacity(spec.total_cws);
    let mut cur_byte = 0u8;
    let mut bit_count = 0u8;
    let mut up = true;
    let mut col = dim as isize - 1;
    while col > 0 {
        if col == 6 {
            col -= 1;
        }
        for step in 0..dim {
            let r = if up { dim - 1 - step } else { step };
            for offset in 0..2 {
                let c = (col - offset) as usize;
                if !fun[r * dim + c] {
                    let bit = grid[r * dim + c] ^ u8::from(mask_bit(mask, r, c));
                    cur_byte = (cur_byte << 1) | bit;
                    bit_count += 1;
                    if bit_count == 8 {
                        raw.push(cur_byte);
                        cur_byte = 0;
                        bit_count = 0;
                        if raw.len() == spec.total_cws {
                            break;
                        }
                    }
                }
            }
            if raw.len() == spec.total_cws {
                break;
            }
        }
        if raw.len() == spec.total_cws {
            break;
        }
        up = !up;
        col -= 2;
    }
    if raw.len() < spec.total_cws {
        return None;
    }

    let total_blocks = spec.g1_blocks + spec.g2_blocks;
    let mut blocks: Vec<(usize, Vec<u8>)> = Vec::with_capacity(total_blocks);
    for _ in 0..spec.g1_blocks {
        blocks.push((
            spec.g1_data,
            Vec::with_capacity(spec.g1_data + spec.ec_per_block),
        ));
    }
    for _ in 0..spec.g2_blocks {
        blocks.push((
            spec.g2_data,
            Vec::with_capacity(spec.g2_data + spec.ec_per_block),
        ));
    }

    let max_data = spec.g1_data.max(spec.g2_data);
    let mut src_idx = 0usize;
    for pos in 0..max_data {
        for (data_len, blk) in &mut blocks {
            if pos < *data_len {
                blk.push(*raw.get(src_idx)?);
                src_idx += 1;
            }
        }
    }
    for _ in 0..spec.ec_per_block {
        for (_, blk) in &mut blocks {
            blk.push(*raw.get(src_idx)?);
            src_idx += 1;
        }
    }

    let mut data_bytes = Vec::new();
    for (data_len, blk) in &mut blocks {
        if !rs_correct(blk, *data_len) {
            return None;
        }
        data_bytes.extend_from_slice(&blk[..*data_len]);
    }

    parse_data_stream(version, &data_bytes)
}

struct BitReader<'a> {
    bytes: &'a [u8],
    bit_pos: usize,
}

impl<'a> BitReader<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, bit_pos: 0 }
    }

    fn remaining(&self) -> usize {
        self.bytes.len() * 8 - self.bit_pos
    }

    fn read_bits(&mut self, count: usize) -> Option<u32> {
        if count > self.remaining() || count > 32 {
            return None;
        }
        let mut out = 0u32;
        for _ in 0..count {
            let byte = self.bytes[self.bit_pos / 8];
            let bit = (byte >> (7 - (self.bit_pos % 8))) & 1;
            out = (out << 1) | u32::from(bit);
            self.bit_pos += 1;
        }
        Some(out)
    }
}

const ALPHANUMERIC_CHARS: &[u8] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ $%*+-./:";

fn parse_data_stream(version: usize, bytes: &[u8]) -> Option<String> {
    let mut bits = BitReader::new(bytes);
    let mut out = Vec::new();

    while bits.remaining() >= 4 {
        let mode = bits.read_bits(4)?;
        if mode == 0 {
            break;
        }
        match mode {
            // Numeric
            1 => {
                let cci_len = if version <= 9 { 10 } else { 12 };
                let count = bits.read_bits(cci_len)? as usize;
                let mut left = count;
                while left >= 3 {
                    let v = bits.read_bits(10)?;
                    out.extend_from_slice(format!("{v:03}").as_bytes());
                    left -= 3;
                }
                if left == 2 {
                    let v = bits.read_bits(7)?;
                    out.extend_from_slice(format!("{v:02}").as_bytes());
                } else if left == 1 {
                    let v = bits.read_bits(4)?;
                    out.extend_from_slice(format!("{v}").as_bytes());
                }
            }
            // Alphanumeric
            2 => {
                let cci_len = if version <= 9 { 9 } else { 11 };
                let count = bits.read_bits(cci_len)? as usize;
                let mut left = count;
                while left >= 2 {
                    let v = bits.read_bits(11)? as usize;
                    out.push(*ALPHANUMERIC_CHARS.get(v / 45)?);
                    out.push(*ALPHANUMERIC_CHARS.get(v % 45)?);
                    left -= 2;
                }
                if left == 1 {
                    let v = bits.read_bits(6)? as usize;
                    out.push(*ALPHANUMERIC_CHARS.get(v)?);
                }
            }
            // Byte
            4 => {
                let cci_len = if version <= 9 { 8 } else { 16 };
                let count = bits.read_bits(cci_len)? as usize;
                for _ in 0..count {
                    out.push(bits.read_bits(8)? as u8);
                }
            }
            // ECI assignment: skip header
            7 => {
                let first = bits.read_bits(8)?;
                if (first & 0x80) != 0 {
                    if (first & 0x40) == 0 {
                        bits.read_bits(8)?;
                    } else {
                        bits.read_bits(16)?;
                    }
                }
            }
            _ => return None,
        }
    }
    String::from_utf8(out).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use qrcode::{EcLevel, QrCode};

    fn render_qr_rgba(data: &str, ec: EcLevel, scale: u32, quiet: u32) -> (u32, u32, Vec<u8>) {
        let code = QrCode::with_error_correction_level(data.as_bytes(), ec).unwrap();
        let w = code.width() as u32;
        let full = (w + quiet * 2) * scale;
        let mut rgba = vec![255u8; (full * full * 4) as usize];
        for r in 0..w {
            for c in 0..w {
                if code[(c as usize, r as usize)] == qrcode::Color::Dark {
                    let x0 = (c + quiet) * scale;
                    let y0 = (r + quiet) * scale;
                    for dy in 0..scale {
                        for dx in 0..scale {
                            let idx = (((y0 + dy) * full + (x0 + dx)) * 4) as usize;
                            rgba[idx] = 15;
                            rgba[idx + 1] = 15;
                            rgba[idx + 2] = 20;
                            rgba[idx + 3] = 255;
                        }
                    }
                }
            }
        }
        (full, full, rgba)
    }

    #[test]
    fn extract_token_validates_ra_urls() {
        assert_eq!(
            extract_remote_auth_token("https://discord.com/ra/abcDEF_0123-xyz"),
            Some("abcDEF_0123-xyz".to_owned())
        );
        assert_eq!(
            extract_remote_auth_token("  https://discord.com/ra/token123  "),
            Some("token123".to_owned())
        );
        assert_eq!(
            extract_remote_auth_token("https://evil.example/ra/abc"),
            None
        );
        assert_eq!(
            extract_remote_auth_token("https://discord.com/ra/abc?foo=1"),
            None
        );
        assert_eq!(extract_remote_auth_token("https://discord.com/ra/"), None);
    }

    #[test]
    fn qr_decoder_round_trips_discord_ra_links_across_ec_levels() {
        let url = "https://discord.com/ra/AbCdEfGhIjKlMnOpQrStUvWxYz_0123456789-abcdef";
        for ec in [EcLevel::L, EcLevel::M, EcLevel::Q, EcLevel::H] {
            let (w, h, rgba) = render_qr_rgba(url, ec, 5, 4);
            let decoded = decode_qr_rgba(w, h, &rgba).expect("decode synthetic QR");
            assert_eq!(decoded.data, url);
            assert_eq!(
                extract_remote_auth_token(&decoded.data).as_deref(),
                Some("AbCdEfGhIjKlMnOpQrStUvWxYz_0123456789-abcdef")
            );
        }
    }

    #[test]
    fn qr_decoder_recovers_inverted_and_damaged_qr_and_png_bytes() {
        let url = "https://discord.com/ra/TestToken_9876543210";
        let (w, h, mut rgba) = render_qr_rgba(url, EcLevel::Q, 4, 3);
        // Flip polarity to light-on-dark.
        for px in rgba.as_chunks_mut::<4>().0 {
            px[0] = 255 - px[0];
            px[1] = 255 - px[1];
            px[2] = 255 - px[2];
        }
        // Corrupt a small patch in the lower-middle data region to exercise RS error correction.
        for y in (h / 2)..(h / 2 + 5) {
            for x in (w / 2)..(w / 2 + 5) {
                let idx = ((y * w + x) * 4) as usize;
                rgba[idx] = 128;
                rgba[idx + 1] = 128;
                rgba[idx + 2] = 128;
            }
        }
        let mut png = Vec::new();
        let encoder = image::codecs::png::PngEncoder::new(&mut png);
        image::ImageEncoder::write_image(encoder, &rgba, w, h, image::ExtendedColorType::Rgba8)
            .unwrap();
        let decoded = decode_qr_image_bytes(&png)
            .unwrap()
            .expect("decode damaged PNG QR");
        assert_eq!(decoded.data, url);
    }
}
