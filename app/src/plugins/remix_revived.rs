//! Pure CPU raster canvas, shape renderer, eraser, cropper, and PNG exporter
//! for `RemixRevived` (`Equicord/src/equicordplugins/remix`).

use image::{ImageEncoder as _, RgbaImage};
use tiny_skia::{
    BlendMode, Color, FillRule, LineCap, LineJoin, Paint, PathBuilder, Pixmap, PixmapPaint, Stroke,
    Transform,
};

pub const ID: &str = "RemixRevived";
pub const MAX_UNDO: usize = 24;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RemixTool {
    Brush,
    Erase,
    Crop,
    Shape,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShapeKind {
    Rectangle,
    Ellipse,
    Line,
    Arrow,
}

pub type ShapePreview = (ShapeKind, bool, (f32, f32), (f32, f32), Color, f32);

impl ShapeKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Rectangle => "Rectangle",
            Self::Ellipse => "Ellipse",
            Self::Line => "Line",
            Self::Arrow => "Arrow",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CropBounds {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl CropBounds {
    pub fn full(w: u32, h: u32) -> Self {
        Self {
            left: 0,
            top: 0,
            right: w as i32,
            bottom: h as i32,
        }
    }

    pub fn normalized(self, w: u32, h: u32) -> Self {
        let max_w = w.max(1) as i32;
        let max_h = h.max(1) as i32;
        let mut l = self.left.clamp(0, max_w - 1);
        let mut r = self.right.clamp(1, max_w);
        if l >= r {
            std::mem::swap(&mut l, &mut r);
            if l == r {
                r = (l + 1).min(max_w);
                l = (r - 1).max(0);
            }
        }
        let mut t = self.top.clamp(0, max_h - 1);
        let mut b = self.bottom.clamp(1, max_h);
        if t >= b {
            std::mem::swap(&mut t, &mut b);
            if t == b {
                b = (t + 1).min(max_h);
                t = (b - 1).max(0);
            }
        }
        Self {
            left: l,
            top: t,
            right: r,
            bottom: b,
        }
    }
}

#[derive(Clone)]
pub struct RemixCanvas {
    pub width: u32,
    pub height: u32,
    base_rgba: RgbaImage,
    base_premul: Pixmap,
    pub overlay: Pixmap,
    undo_stack: Vec<Pixmap>,
    pub crop: CropBounds,
}

impl RemixCanvas {
    pub fn from_image_bytes(bytes: &[u8]) -> Result<Self, String> {
        let dyn_img = image::load_from_memory(bytes).map_err(|e| format!("decode image: {e}"))?;
        let rgba = dyn_img.to_rgba8();
        Ok(Self::from_rgba(rgba))
    }

    pub fn from_rgba(rgba: RgbaImage) -> Self {
        let width = rgba.width().max(1);
        let height = rgba.height().max(1);
        let mut base_premul = Pixmap::new(width, height).expect("pixmap dimensions");
        for (dst, src) in base_premul
            .data_mut()
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(rgba.as_raw().as_chunks::<4>().0.iter())
        {
            let a = u16::from(src[3]);
            dst[0] = ((u16::from(src[0]) * a + 127) / 255) as u8;
            dst[1] = ((u16::from(src[1]) * a + 127) / 255) as u8;
            dst[2] = ((u16::from(src[2]) * a + 127) / 255) as u8;
            dst[3] = src[3];
        }
        let overlay = Pixmap::new(width, height).expect("overlay dimensions");
        Self {
            width,
            height,
            base_rgba: rgba,
            base_premul,
            overlay,
            undo_stack: Vec::new(),
            crop: CropBounds::full(width, height),
        }
    }

    pub fn push_undo(&mut self) {
        if self.undo_stack.len() >= MAX_UNDO {
            self.undo_stack.remove(0);
        }
        self.undo_stack.push(self.overlay.clone());
    }

    pub fn undo(&mut self) -> bool {
        if let Some(prev) = self.undo_stack.pop() {
            self.overlay = prev;
            true
        } else {
            false
        }
    }

    pub fn clear_overlay(&mut self) {
        self.push_undo();
        self.overlay.fill(Color::TRANSPARENT);
    }

    pub fn reset_crop(&mut self) {
        self.crop = CropBounds::full(self.width, self.height);
    }

    pub fn draw_brush_segment(
        &mut self,
        x0: f32,
        y0: f32,
        x1: f32,
        y1: f32,
        color: Color,
        size: f32,
    ) {
        let mut paint = Paint::default();
        paint.set_color(color);
        paint.anti_alias = true;
        let stroke = Stroke {
            width: size.clamp(1.0, 500.0),
            line_cap: LineCap::Round,
            line_join: LineJoin::Round,
            ..Stroke::default()
        };
        let mut pb = PathBuilder::new();
        pb.move_to(x0, y0);
        pb.line_to(x1, y1);
        if let Some(path) = pb.finish() {
            self.overlay
                .stroke_path(&path, &paint, &stroke, Transform::identity(), None);
        }
    }

    pub fn draw_erase_segment(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, size: f32) {
        let mut paint = Paint::default();
        paint.set_color(Color::WHITE);
        paint.blend_mode = BlendMode::Clear;
        paint.anti_alias = true;
        let stroke = Stroke {
            width: size.clamp(1.0, 500.0),
            line_cap: LineCap::Round,
            line_join: LineJoin::Round,
            ..Stroke::default()
        };
        let mut pb = PathBuilder::new();
        pb.move_to(x0, y0);
        pb.line_to(x1, y1);
        if let Some(path) = pb.finish() {
            self.overlay
                .stroke_path(&path, &paint, &stroke, Transform::identity(), None);
        }
    }

    pub fn commit_shape(
        &mut self,
        shape: ShapeKind,
        fill: bool,
        p0: (f32, f32),
        p1: (f32, f32),
        color: Color,
        size: f32,
    ) {
        self.push_undo();
        draw_shape(&mut self.overlay, shape, fill, p0, p1, color, size);
    }

    /// Composites base image + annotation overlay + optional live shape preview + optional crop shade,
    /// returning premultiplied-unwrapped BGRA bytes ready for GPUI `Image::Frame`.
    pub fn render_preview_bgra(
        &self,
        shape_preview: Option<ShapePreview>,
        show_crop_overlay: bool,
    ) -> Vec<u8> {
        let mut comp = self.base_premul.clone();
        comp.draw_pixmap(
            0,
            0,
            self.overlay.as_ref(),
            &PixmapPaint::default(),
            Transform::identity(),
            None,
        );
        if let Some((shape, fill, p0, p1, color, size)) = shape_preview {
            draw_shape(&mut comp, shape, fill, p0, p1, color, size);
        }
        if show_crop_overlay {
            draw_crop_mask(&mut comp, self.crop.normalized(self.width, self.height));
        }
        let mut out = comp.take();
        // Un-premultiply RGBA -> BGRA for GPUI RenderImage.
        for px in out.as_chunks_mut::<4>().0.iter_mut() {
            let a = px[3];
            let (r, g, b) = if a == 0 {
                (0, 0, 0)
            } else if a == 255 {
                (px[0], px[1], px[2])
            } else {
                let af = f32::from(a) / 255.0;
                (
                    (f32::from(px[0]) / af).round().clamp(0.0, 255.0) as u8,
                    (f32::from(px[1]) / af).round().clamp(0.0, 255.0) as u8,
                    (f32::from(px[2]) / af).round().clamp(0.0, 255.0) as u8,
                )
            };
            px[0] = b;
            px[1] = g;
            px[2] = r;
            px[3] = a;
        }
        out
    }

    pub fn export_png(&self) -> Result<Vec<u8>, String> {
        let mut comp = self.base_premul.clone();
        comp.draw_pixmap(
            0,
            0,
            self.overlay.as_ref(),
            &PixmapPaint::default(),
            Transform::identity(),
            None,
        );
        let bounds = self.crop.normalized(self.width, self.height);
        let cw = (bounds.right - bounds.left).max(1) as u32;
        let ch = (bounds.bottom - bounds.top).max(1) as u32;
        let src_w = self.width as usize;
        let raw = comp.data();
        let mut cropped_rgba = Vec::with_capacity((cw * ch * 4) as usize);
        for y in bounds.top..bounds.bottom {
            let row_start = (y as usize) * src_w;
            for x in bounds.left..bounds.right {
                let off = (row_start + x as usize) * 4;
                let a = raw[off + 3];
                if a == 0 {
                    cropped_rgba.extend_from_slice(&[0, 0, 0, 0]);
                } else if a == 255 {
                    cropped_rgba.extend_from_slice(&[raw[off], raw[off + 1], raw[off + 2], 255]);
                } else {
                    let af = f32::from(a) / 255.0;
                    cropped_rgba.push((f32::from(raw[off]) / af).round().clamp(0.0, 255.0) as u8);
                    cropped_rgba
                        .push((f32::from(raw[off + 1]) / af).round().clamp(0.0, 255.0) as u8);
                    cropped_rgba
                        .push((f32::from(raw[off + 2]) / af).round().clamp(0.0, 255.0) as u8);
                    cropped_rgba.push(a);
                }
            }
        }
        let mut out = Vec::new();
        let enc = image::codecs::png::PngEncoder::new(&mut out);
        enc.write_image(&cropped_rgba, cw, ch, image::ExtendedColorType::Rgba8)
            .map_err(|e| format!("encode remix png: {e}"))?;
        let _ = &self.base_rgba;
        Ok(out)
    }
}

pub fn draw_shape(
    pixmap: &mut Pixmap,
    shape: ShapeKind,
    fill: bool,
    p0: (f32, f32),
    p1: (f32, f32),
    color: Color,
    size: f32,
) {
    let mut paint = Paint::default();
    paint.set_color(color);
    paint.anti_alias = true;
    let stroke = Stroke {
        width: size.clamp(1.0, 500.0),
        line_cap: LineCap::Butt,
        line_join: LineJoin::Miter,
        ..Stroke::default()
    };
    let (x0, y0) = p0;
    let (x1, y1) = p1;
    match shape {
        ShapeKind::Rectangle => {
            let left = x0.min(x1);
            let top = y0.min(y1);
            let w = (x1 - x0).abs().max(1.0);
            let h = (y1 - y0).abs().max(1.0);
            if let Some(rect) = tiny_skia::Rect::from_xywh(left, top, w, h) {
                let path = PathBuilder::from_rect(rect);
                if fill {
                    pixmap.fill_path(
                        &path,
                        &paint,
                        FillRule::Winding,
                        Transform::identity(),
                        None,
                    );
                } else {
                    pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
                }
            }
        }
        ShapeKind::Ellipse => {
            let left = x0.min(x1);
            let top = y0.min(y1);
            let w = (x1 - x0).abs().max(1.0);
            let h = (y1 - y0).abs().max(1.0);
            if let Some(rect) = tiny_skia::Rect::from_xywh(left, top, w, h)
                && let Some(path) = PathBuilder::from_oval(rect)
            {
                if fill {
                    pixmap.fill_path(
                        &path,
                        &paint,
                        FillRule::Winding,
                        Transform::identity(),
                        None,
                    );
                } else {
                    pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
                }
            }
        }
        ShapeKind::Line | ShapeKind::Arrow => {
            let mut pb = PathBuilder::new();
            pb.move_to(x0, y0);
            pb.line_to(x1, y1);
            if let Some(path) = pb.finish() {
                pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
            }
            if shape == ShapeKind::Arrow {
                let angle = (y1 - y0).atan2(x1 - x0);
                let head_len = (size * 1.4).max(12.0);
                let spread = std::f32::consts::FRAC_PI_6;
                let mut hb = PathBuilder::new();
                hb.move_to(x1, y1);
                hb.line_to(
                    x1 - head_len * (angle - spread).cos(),
                    y1 - head_len * (angle - spread).sin(),
                );
                hb.line_to(
                    x1 - head_len * (angle + spread).cos(),
                    y1 - head_len * (angle + spread).sin(),
                );
                hb.close();
                if let Some(hpath) = hb.finish() {
                    if fill {
                        pixmap.fill_path(
                            &hpath,
                            &paint,
                            FillRule::Winding,
                            Transform::identity(),
                            None,
                        );
                    } else {
                        pixmap.stroke_path(&hpath, &paint, &stroke, Transform::identity(), None);
                    }
                }
            }
        }
    }
}

fn draw_crop_mask(pixmap: &mut Pixmap, bounds: CropBounds) {
    let w = pixmap.width() as f32;
    let h = pixmap.height() as f32;
    let l = bounds.left as f32;
    let t = bounds.top as f32;
    let r = bounds.right as f32;
    let b = bounds.bottom as f32;

    let mut dim = Paint::default();
    dim.set_color_rgba8(0, 0, 0, 175);

    for rect in [
        tiny_skia::Rect::from_xywh(0.0, 0.0, w, t),
        tiny_skia::Rect::from_xywh(0.0, b, w, (h - b).max(0.0)),
        tiny_skia::Rect::from_xywh(0.0, t, l, (b - t).max(0.0)),
        tiny_skia::Rect::from_xywh(r, t, (w - r).max(0.0), (b - t).max(0.0)),
    ]
    .into_iter()
    .flatten()
    {
        pixmap.fill_rect(rect, &dim, Transform::identity(), None);
    }

    if let Some(border) = tiny_skia::Rect::from_xywh(l, t, (r - l).max(1.0), (b - t).max(1.0)) {
        let mut white = Paint::default();
        white.set_color(Color::WHITE);
        white.anti_alias = true;
        let path = PathBuilder::from_rect(border);
        let stroke = Stroke {
            width: 3.0,
            ..Stroke::default()
        };
        pixmap.stroke_path(&path, &white, &stroke, Transform::identity(), None);
        for (hx, hy) in [(l, t), (r, t), (l, b), (r, b)] {
            if let Some(handle) = PathBuilder::from_circle(hx, hy, 8.0) {
                pixmap.fill_path(
                    &handle,
                    &white,
                    FillRule::Winding,
                    Transform::identity(),
                    None,
                );
            }
        }
    }
}

pub fn parse_hex_color(raw: &str) -> Option<Color> {
    let hex = raw.trim().strip_prefix('#').unwrap_or(raw.trim());
    if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
    let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
    let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
    Some(Color::from_rgba8(r, g, b, 255))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn brush_erase_undo_and_crop_export_work() {
        let base = RgbaImage::from_pixel(40, 40, image::Rgba([10, 20, 30, 255]));
        let mut canvas = RemixCanvas::from_rgba(base);

        canvas.push_undo();
        canvas.draw_brush_segment(5.0, 5.0, 20.0, 20.0, Color::from_rgba8(255, 0, 0, 255), 8.0);
        // Brush pixel is painted red on overlay.
        assert_ne!(canvas.overlay.pixel(10, 10).map(|p| p.red()), Some(0));

        canvas.push_undo();
        canvas.draw_erase_segment(10.0, 10.0, 10.0, 10.0, 12.0);
        // Destination-out clears overlay without touching base.
        assert_eq!(canvas.overlay.pixel(10, 10).map(|p| p.alpha()), Some(0));

        assert!(canvas.undo());
        assert_ne!(canvas.overlay.pixel(10, 10).map(|p| p.alpha()), Some(0));

        canvas.commit_shape(
            ShapeKind::Arrow,
            true,
            (2.0, 30.0),
            (35.0, 30.0),
            Color::from_rgba8(0, 255, 0, 255),
            4.0,
        );
        canvas.crop = CropBounds {
            left: 5,
            top: 5,
            right: 25,
            bottom: 35,
        };
        let png_bytes = canvas.export_png().expect("export png");
        let decoded = image::load_from_memory(&png_bytes).expect("decode exported");
        assert_eq!((decoded.width(), decoded.height()), (20, 30));
    }
}
