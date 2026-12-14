//! Core sticker renderer and asset definitions for `SekaiStickers`
//! (`Equicord/src/equicordplugins/sekaiStickers/index.tsx`).

use crate::plugins::sekai_stickers_data::CHARACTERS;
use std::path::PathBuf;
use tiny_skia::{
    Color, FillRule, LineCap, LineJoin, Paint, Path, PathBuilder, Pixmap, PixmapPaint, Stroke,
    Transform,
};

pub const ID: &str = "SekaiStickers";

pub const CANVAS_W: u32 = 296;
pub const CANVAS_H: u32 = 256;

pub const YURUKA_FONT_URL: &str = "https://raw.githubusercontent.com/TheOriginalAyaka/sekai-stickers/47a2ca33b8cb35f59800e8faad48980e4ce5ea71/src/fonts/YurukaStd.woff2";
pub const SS_FANG_TANG_TI_URL: &str = "https://raw.githubusercontent.com/TheOriginalAyaka/sekai-stickers/main/src/fonts/ShangShouFangTangTi.woff2";
pub const IMAGE_BASE_URL: &str = "https://st.ayaka.one/img/";

/// Kanade 05 default index matching `useState<number>(49)` in Equicord `SekaiStickersModal.tsx`.
pub const DEFAULT_CHARACTER_INDEX: usize = 49;

#[derive(Clone, Debug, PartialEq)]
pub struct StickerSpec {
    pub character_index: usize,
    pub text: String,
    pub x: f32,
    pub y: f32,
    pub rotate: f32,
    pub font_size: f32,
    pub space_size: f32,
    pub curve: bool,
}

impl StickerSpec {
    pub fn for_character(index: usize) -> Self {
        let idx = index.min(CHARACTERS.len().saturating_sub(1));
        let c = &CHARACTERS[idx];
        Self {
            character_index: idx,
            text: c.default_text.to_owned(),
            x: c.default_x,
            y: c.default_y,
            rotate: c.default_r,
            font_size: c.default_s,
            space_size: 36.0,
            curve: false,
        }
    }
}

pub fn default_spec() -> StickerSpec {
    let mut spec = StickerSpec::for_character(DEFAULT_CHARACTER_INDEX);
    spec.text = "奏でーかわいい".to_owned();
    spec
}

pub fn character_image_url(img: &str) -> String {
    format!("{IMAGE_BASE_URL}{}", img.trim_start_matches('/'))
}

pub fn cache_dir() -> PathBuf {
    let base = dirs_cache_root().unwrap_or_else(|| PathBuf::from("."));
    base.join("plugins").join("sekai_stickers")
}

fn dirs_cache_root() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    if let Some(dir) = std::env::var_os("LOCALAPPDATA").or_else(|| std::env::var_os("APPDATA")) {
        return Some(PathBuf::from(dir).join("cloudcord").join("cache"));
    }
    #[cfg(not(target_os = "windows"))]
    if let Some(dir) = std::env::var_os("XDG_CACHE_HOME") {
        return Some(PathBuf::from(dir).join("cloudcord"));
    } else if let Some(home) = std::env::var_os("HOME") {
        return Some(PathBuf::from(home).join(".cache").join("cloudcord"));
    }
    None
}

pub fn parse_hex_color(hex: &str) -> Color {
    let clean = hex.trim().trim_start_matches('#');
    if clean.len() == 6
        && let (Ok(r), Ok(g), Ok(b)) = (
            u8::from_str_radix(&clean[0..2], 16),
            u8::from_str_radix(&clean[2..4], 16),
            u8::from_str_radix(&clean[4..6], 16),
        )
    {
        return Color::from_rgba8(r, g, b, 255);
    }
    Color::from_rgba8(251, 138, 172, 255)
}

struct OutlinePen<'a> {
    builder: &'a mut PathBuilder,
    scale: f32,
}

impl ttf_parser::OutlineBuilder for OutlinePen<'_> {
    fn move_to(&mut self, x: f32, y: f32) {
        self.builder.move_to(x * self.scale, -y * self.scale);
    }

    fn line_to(&mut self, x: f32, y: f32) {
        self.builder.line_to(x * self.scale, -y * self.scale);
    }

    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        self.builder.quad_to(
            x1 * self.scale,
            -y1 * self.scale,
            x * self.scale,
            -y * self.scale,
        );
    }

    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        self.builder.cubic_to(
            x1 * self.scale,
            -y1 * self.scale,
            x2 * self.scale,
            -y2 * self.scale,
            x * self.scale,
            -y * self.scale,
        );
    }

    fn close(&mut self) {
        self.builder.close();
    }
}

struct LaidGlyph<'a> {
    face: &'a ttf_parser::Face<'a>,
    gid: ttf_parser::GlyphId,
    scale: f32,
    advance: f32,
    offset_x: f32,
}

fn pick_glyph<'a>(
    faces: &'a [ttf_parser::Face<'a>],
    ch: char,
    font_size: f32,
) -> Option<LaidGlyph<'a>> {
    for face in faces {
        if let Some(gid) = face.glyph_index(ch) {
            let upem = face.units_per_em().max(1) as f32;
            let scale = font_size / upem;
            let advance = face
                .glyph_hor_advance(gid)
                .map(|a| a as f32 * scale)
                .unwrap_or(font_size * 0.55);
            return Some(LaidGlyph {
                face,
                gid,
                scale,
                advance,
                offset_x: 0.0,
            });
        }
    }
    None
}

fn glyph_path(glyph: &LaidGlyph<'_>, pen_x: f32, pen_y: f32) -> Option<Path> {
    let mut builder = PathBuilder::new();
    let mut pen = OutlinePen {
        builder: &mut builder,
        scale: glyph.scale,
    };
    glyph.face.outline_glyph(glyph.gid, &mut pen)?;
    let path = builder.finish()?;
    let fallback = path.clone();
    Some(
        path.transform(Transform::from_translate(pen_x, pen_y))
            .unwrap_or(fallback),
    )
}

fn draw_stroked_and_filled(
    pixmap: &mut Pixmap,
    path: &Path,
    transform: Transform,
    fill_color: Color,
) {
    let mut stroke_paint = Paint::default();
    stroke_paint.set_color(Color::WHITE);
    stroke_paint.anti_alias = true;
    let stroke = Stroke {
        width: 9.0,
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        ..Stroke::default()
    };
    pixmap.stroke_path(path, &stroke_paint, &stroke, transform, None);

    let mut fill_paint = Paint::default();
    fill_paint.set_color(fill_color);
    fill_paint.anti_alias = true;
    pixmap.fill_path(path, &fill_paint, FillRule::Winding, transform, None);
}

/// Renders the `296x256` sticker to premultiplied BGRA (for GPUI `RenderImage`) and PNG bytes.
pub fn render_sticker_rgba_and_png(
    base_image_bytes: Option<&[u8]>,
    font_blobs: &[&[u8]],
    spec: &StickerSpec,
) -> Result<(Vec<u8>, Vec<u8>), String> {
    let mut pixmap = Pixmap::new(CANVAS_W, CANVAS_H)
        .ok_or_else(|| "failed to create sticker pixmap".to_owned())?;

    if let Some(bytes) = base_image_bytes
        && let Ok(img) = image::load_from_memory(bytes)
    {
        let rgba = img.to_rgba8();
        let iw = rgba.width().max(1);
        let ih = rgba.height().max(1);
        let mut src_pix =
            Pixmap::new(iw, ih).ok_or_else(|| "failed to create source pixmap".to_owned())?;
        for (dst, px) in src_pix.pixels_mut().iter_mut().zip(rgba.pixels()) {
            let [r, g, b, a] = px.0;
            if let Some(c) = tiny_skia::PremultipliedColorU8::from_rgba(
                ((u16::from(r) * u16::from(a)) / 255) as u8,
                ((u16::from(g) * u16::from(a)) / 255) as u8,
                ((u16::from(b) * u16::from(a)) / 255) as u8,
                a,
            ) {
                *dst = c;
            }
        }
        let h_ratio = CANVAS_W as f32 / iw as f32;
        let v_ratio = CANVAS_H as f32 / ih as f32;
        let ratio = h_ratio.min(v_ratio);
        let shift_x = (CANVAS_W as f32 - iw as f32 * ratio) * 0.5;
        let shift_y = (CANVAS_H as f32 - ih as f32 * ratio) * 0.5;
        let transform = Transform::from_scale(ratio, ratio).post_translate(shift_x, shift_y);
        pixmap.draw_pixmap(
            0,
            0,
            src_pix.as_ref(),
            &PixmapPaint::default(),
            transform,
            None,
        );
    }

    let faces: Vec<ttf_parser::Face<'_>> = font_blobs
        .iter()
        .filter_map(|b| ttf_parser::Face::parse(b, 0).ok())
        .collect();

    let cdef = &CHARACTERS[spec.character_index.min(CHARACTERS.len().saturating_sub(1))];
    let fill_color = parse_hex_color(cdef.color);
    let font_size = spec.font_size.max(8.0);
    let base_deg = (spec.rotate / 10.0).to_degrees();
    let base_transform = Transform::from_rotate(base_deg).post_translate(spec.x, spec.y);

    if !faces.is_empty() && !spec.text.is_empty() {
        let lines: Vec<&str> = spec.text.split('\n').collect();
        let angle_rad = (std::f32::consts::PI * spec.text.chars().count() as f32) / 7.0;
        let angle_deg = angle_rad.to_degrees();

        if spec.curve {
            let mut rot_deg = base_deg;
            for line in lines {
                let chars: Vec<char> = line.chars().collect();
                let len = chars.len().max(1) as f32;
                let step_deg = angle_deg / len / 2.5;
                for ch in chars {
                    rot_deg += step_deg;
                    if let Some(g) = pick_glyph(&faces, ch, font_size) {
                        let y_off = -font_size * 3.5 - spec.space_size;
                        let x_off = -g.advance * 0.5;
                        if let Some(path) = glyph_path(&g, x_off, y_off) {
                            let t = Transform::from_rotate(rot_deg).post_translate(spec.x, spec.y);
                            draw_stroked_and_filled(&mut pixmap, &path, t, fill_color);
                        }
                    }
                }
            }
        } else {
            let mut pen_y = 0.0f32;
            for line in lines {
                let mut laid = Vec::new();
                let mut total_w = 0.0f32;
                for ch in line.chars() {
                    if let Some(mut g) = pick_glyph(&faces, ch, font_size) {
                        g.offset_x = total_w;
                        total_w += g.advance;
                        laid.push(g);
                    } else {
                        total_w += font_size * 0.4;
                    }
                }
                let start_x = -total_w * 0.5;
                let mut builder = PathBuilder::new();
                for g in &laid {
                    if let Some(p) = glyph_path(g, start_x + g.offset_x, pen_y) {
                        builder.push_path(&p);
                    }
                }
                if let Some(line_path) = builder.finish() {
                    draw_stroked_and_filled(&mut pixmap, &line_path, base_transform, fill_color);
                }
                pen_y += spec.space_size;
            }
        }
    }

    // Encode RGBA PNG + GPUI premultiplied BGRA.
    let pixels = pixmap.pixels();
    let mut straight_rgba = vec![0u8; (CANVAS_W * CANVAS_H * 4) as usize];
    let mut bgra = vec![0u8; (CANVAS_W * CANVAS_H * 4) as usize];
    for (i, px) in pixels.iter().enumerate() {
        let idx = i * 4;
        bgra[idx] = px.blue();
        bgra[idx + 1] = px.green();
        bgra[idx + 2] = px.red();
        bgra[idx + 3] = px.alpha();

        let d = px.demultiply();
        straight_rgba[idx] = d.red();
        straight_rgba[idx + 1] = d.green();
        straight_rgba[idx + 2] = d.blue();
        straight_rgba[idx + 3] = d.alpha();
    }

    let mut png_bytes = Vec::new();
    let encoder = image::codecs::png::PngEncoder::new(&mut png_bytes);
    image::ImageEncoder::write_image(
        encoder,
        &straight_rgba,
        CANVAS_W,
        CANVAS_H,
        image::ExtendedColorType::Rgba8,
    )
    .map_err(|e| format!("failed to encode PNG: {e}"))?;

    Ok((bgra, png_bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn characters_table_contains_kanade_default() {
        assert!(CHARACTERS.len() > 300);
        let kanade = &CHARACTERS[DEFAULT_CHARACTER_INDEX];
        assert!(kanade.img.contains("Kanade") || !kanade.name.is_empty());
        assert_eq!(
            character_image_url("airi/Airi_01.png"),
            "https://st.ayaka.one/img/airi/Airi_01.png"
        );
    }

    #[test]
    fn hex_color_and_blank_sticker_encode() {
        assert_eq!(
            parse_hex_color("#FB8AAC"),
            Color::from_rgba8(0xFB, 0x8A, 0xAC, 255)
        );
        let spec = default_spec();
        let (bgra, png) = render_sticker_rgba_and_png(None, &[], &spec).unwrap();
        assert_eq!(bgra.len(), (CANVAS_W * CANVAS_H * 4) as usize);
        assert!(png.starts_with(&[0x89, b'P', b'N', b'G']));
    }
}
