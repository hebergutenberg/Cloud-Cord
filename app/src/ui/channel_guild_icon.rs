//! The server icon of a channel row in the destination list (module 255266 `SMALL_32`, stylesheet NKPsbl): a 24px
//! tile cut by `svg-mask-guild-icon-with-channel-type` (the squircle with a circle of radius 0.5 taken out of its
//! lower right corner), showing the server's picture or, without one, its acronym on `--background-mod-strong`. The
//! channel's type is badged 20px wide over the cut: 12px to the right of the tile's edge and 9px down.
use super::color;
use gpui::{AnyElement, Image, ImageFormat, IntoElement, ParentElement, Styled, div, img, px, svg};
use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};

/// `L.SMALL_32`: the tile's side.
const TILE: f32 = 24.;
/// `.iconWithGuildIcon_NKPsbl`: 12px of glyph in 4px of padding, started 12px in and `margin-top: -15px` from the
/// tile's bottom.
const BADGE: f32 = 20.;
const BADGE_LEFT: f32 = 12.;
const BADGE_TOP: f32 = TILE - 15.;

/// The squircle (`svg-mask-squircle`) of the official mask, in a 1x1 box.
const SQUIRCLE: &str = "M0 0.464C0 0.301585 0 0.220377 0.0316081 0.158343C0.0594114 0.103776 0.103776 0.0594114 0.158343 0.0316081C0.220377 0 0.301585 0 0.464 0H0.536C0.698415 0 0.779623 0 0.841657 0.0316081C0.896224 0.0594114 0.940589 0.103776 0.968392 0.158343C1 0.220377 1 0.301585 1 0.464V0.536C1 0.698415 1 0.779623 0.968392 0.841657C0.940589 0.896224 0.896224 0.940589 0.841657 0.968392C0.779623 1 0.698415 1 0.536 1H0.464C0.301585 1 0.220377 1 0.158343 0.968392C0.103776 0.940589 0.0594114 0.896224 0.0316081 0.841657C0 0.779623 0 0.698415 0 0.536V0.464Z";

/// `_[SMALL_32]` of module 255266: the acronym's font size by its length (one letter 13, two 11, more 10).
pub(super) fn acronym_size(length: usize) -> f32 {
    const SIZES: [f32; 7] = [13., 11., 10., 10., 10., 10., 10.];
    SIZES[length.clamp(1, SIZES.len()) - 1]
}

fn mask_defs() -> String {
    format!(
        r##"<mask id="m"><path fill="#fff" d="{SQUIRCLE}"/><circle cx="0.9" cy="0.9" r="0.5" fill="#000"/></mask>"##
    )
}

/// The mask alone, filled with `fill` (`#rrggbb`) at `opacity`.
fn solid_svg(fill: &str, opacity: f32) -> String {
    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1 1" width="1" height="1">{defs}<rect width="1" height="1" fill="{fill}" fill-opacity="{opacity}" mask="url(#m)"/></svg>"##,
        defs = mask_defs()
    )
}

#[derive(Clone, Hash, PartialEq, Eq)]
struct MaskedSource(Arc<Image>);
struct MaskedPicture;

impl gpui::Asset for MaskedPicture {
    type Source = MaskedSource;
    type Output = Option<Arc<gpui::RenderImage>>;

    fn load(
        source: Self::Source,
        cx: &mut gpui::App,
    ) -> impl std::future::Future<Output = Self::Output> + Send + 'static {
        let renderer = cx.svg_renderer();
        async move {
            let original = source.0.to_image_data(renderer.clone()).ok()?;
            let mask = renderer.parse_svg(solid_svg("#000", 1.).as_bytes()).ok()?;
            let mut frames = Vec::new();
            for index in 0..original.frame_count() {
                let size = original.size(index);
                let cut = renderer
                    .render_parsed(&mask, gpui::SvgSize::ExactSize(size))
                    .ok()?;
                let mut pixels = original.as_bytes(index)?.to_vec();
                for (pixel, cut) in pixels
                    .as_chunks_mut::<4>()
                    .0
                    .iter_mut()
                    .zip(cut.as_bytes(0)?.as_chunks::<4>().0.iter())
                {
                    pixel[3] = ((u16::from(pixel[3]) * u16::from(cut[3]) + 127) / 255) as u8;
                }
                let buffer = image::RgbaImage::from_raw(
                    u32::from(size.width),
                    u32::from(size.height),
                    pixels,
                )?;
                frames.push(image::Frame::from_parts(
                    buffer,
                    0,
                    0,
                    original.delay(index),
                ));
            }
            Some(Arc::new(gpui::RenderImage::new(frames)))
        }
    }
}

/// The acronym tile's background: the mask filled with `--background-mod-strong`, made once per colour.
fn plate() -> Arc<Image> {
    static PLATES: LazyLock<Mutex<HashMap<[u8; 4], Arc<Image>>>> =
        LazyLock::new(|| Mutex::new(HashMap::new()));
    let fill = color("--background-mod-strong");
    let byte = |value: f32| (value.clamp(0., 1.) * 255.).round() as u8;
    let key = [byte(fill.r), byte(fill.g), byte(fill.b), byte(fill.a)];
    let mut plates = PLATES
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    plates
        .entry(key)
        .or_insert_with(|| {
            let hex = format!("#{:02x}{:02x}{:02x}", key[0], key[1], key[2]);
            let svg = solid_svg(&hex, f32::from(key[3]) / 255.);
            Arc::new(Image::from_bytes(ImageFormat::Svg, svg.into_bytes()))
        })
        .clone()
}

/// The icon of a channel row: the server's `picture` or its `acronym`, with the channel's type badged on it.
pub(super) fn channel_guild_icon(
    picture: Option<Arc<Image>>,
    acronym: &str,
    voice: bool,
) -> AnyElement {
    let tile = match picture {
        Some(picture) => {
            let source = MaskedSource(picture);
            img(move |window: &mut gpui::Window, cx: &mut gpui::App| {
                window
                    .use_asset::<MaskedPicture>(&source, cx)
                    .flatten()
                    .map(Ok)
            })
            .size(px(TILE))
            .into_any_element()
        }
        None => div()
            .relative()
            .size(px(TILE))
            .child(img(plate()).size(px(TILE)))
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .whitespace_nowrap()
                    .text_size(px(acronym_size(acronym.chars().count())))
                    .line_height(gpui::relative(1.2))
                    .font_weight(gpui::FontWeight(500.))
                    .text_color(color("--text-default"))
                    .child(acronym.to_owned()),
            )
            .into_any_element(),
    };
    div()
        .relative()
        .flex_none()
        .w(px(BADGE_LEFT + BADGE))
        .h(px(BADGE_TOP + BADGE))
        .child(tile)
        .child(
            div()
                .absolute()
                .left(px(BADGE_LEFT))
                .top(px(BADGE_TOP))
                .size(px(BADGE))
                .p(px(4.))
                .rounded_full()
                .bg(color("--background-mod-strong"))
                .child(
                    svg()
                        .path(if voice {
                            "icons/voice_channel.svg"
                        } else {
                            "icons/text_channel.svg"
                        })
                        .size(px(12.))
                        .text_color(color("--text-subtle")),
                ),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_acronym_shrinks_with_its_length() {
        assert_eq!(acronym_size(1), 13.);
        assert_eq!(acronym_size(2), 11.);
        assert_eq!(acronym_size(3), 10.);
        assert_eq!(acronym_size(12), 10.);
        assert_eq!(acronym_size(0), 13.);
    }

    #[test]
    fn the_badge_sits_over_the_cut_corner() {
        assert_eq!((BADGE_LEFT, BADGE_TOP), (12., 9.));
    }
}
