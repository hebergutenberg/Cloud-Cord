//! Paste into the composer: a copied picture or files become pending uploads, text goes into the field, and a message
//! over the length limit opens the "Your message is too long..." dialog (module 798612) that uploads it as `message.txt`.
//! The clipboard item is passed in, so tests and the harness never touch the system clipboard.

use super::modal::{self, Spec, Tone};
use super::{Root, color};
use gpui::{
    AnyElement, ClipboardEntry, ClipboardItem, Context, FontWeight, ImageFormat, IntoElement, div,
    prelude::*, px,
};
use std::path::PathBuf;

/// `MAX_MESSAGE_LENGTH` and the Nitro one.
pub(super) const MAX_LENGTH: usize = 2000;
pub(super) const MAX_LENGTH_PREMIUM: usize = 4000;

/// The name a pasted picture gets (`image.png`), and the file a long message becomes.
const PASTED_IMAGE: &str = "image";
const LONG_MESSAGE_FILE: &str = "message.txt";

/// A fresh folder under the system temp directory, so pasted files keep their official names.
fn scratch_dir() -> Option<PathBuf> {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_nanos();
    let dir = std::env::temp_dir()
        .join("cloudcord-paste")
        .join(nanos.to_string());
    std::fs::create_dir_all(&dir).ok()?;
    Some(dir)
}

/// The bytes and extension a pasted picture is uploaded as: the common web formats as they are, anything else
/// (the clipboard's bitmap) re-encoded to PNG.
fn picture_file(format: ImageFormat, bytes: &[u8]) -> Option<(Vec<u8>, &'static str)> {
    if matches!(
        format,
        ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::Gif | ImageFormat::Webp
    ) {
        return Some((bytes.to_vec(), format.extension()));
    }
    let decoded = image::load_from_memory(bytes).ok()?;
    let mut out = Vec::new();
    decoded
        .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
        .ok()?;
    Some((out, "png"))
}

/// What one paste attaches. A screenshot from the Snipping Tool sits on the clipboard as a bitmap and as a temporary
/// file; reading both would attach it twice.
#[derive(Debug, PartialEq, Eq)]
enum PastedSource {
    Files,
    Picture,
    Nothing,
}

/// Exactly one source per paste: copied files win, except a picture alongside a single image file (the Snipping
/// Tool screenshot case), which pastes as the picture, named `image.png` as in the official client.
fn pasted_source(has_picture: bool, files: &[PathBuf]) -> PastedSource {
    let image_file = |path: &PathBuf| {
        path.extension()
            .and_then(|e| e.to_str())
            .is_some_and(|ext| {
                matches!(
                    ext.to_ascii_lowercase().as_str(),
                    "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp"
                )
            })
    };
    match (has_picture, files.is_empty()) {
        (true, false) if files.len() == 1 && image_file(&files[0]) => PastedSource::Picture,
        (true, false) => PastedSource::Files,
        (true, true) => PastedSource::Picture,
        (false, false) => PastedSource::Files,
        (false, true) => PastedSource::Nothing,
    }
}

/// What the composer's character count shows (modules 246049 and 263582).
#[derive(Debug, PartialEq, Eq)]
pub(super) struct CounterState {
    /// `limit - length`: negative when over.
    pub remaining: i64,
    /// The wheel before the number (`I && M`): a Nitro account past 2000 characters and not over its limit.
    pub flair: bool,
    /// The "Send longer messages with Discord Nitro!" hint (`v && !k`): an account without the longer limit.
    pub upsell: bool,
}

/// `isVisible` of 263582: shown once the remaining count is at or below a tenth of the limit, and for a Nitro account
/// from 2001 characters while not over.
pub(super) fn counter_state(length: usize, limit: usize, longer: bool) -> Option<CounterState> {
    let remaining = limit as i64 - length as i64;
    let near = remaining <= (limit / 10) as i64;
    let flair = longer && length > MAX_LENGTH && remaining >= 0;
    (flair || near).then_some(CounterState {
        remaining,
        flair,
        upsell: !longer && near,
    })
}

fn same_png(path: &std::path::Path, picture: &[u8]) -> bool {
    if !path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("png"))
        || !picture.starts_with(b"\x89PNG\r\n\x1a\n")
    {
        return false;
    }
    let Ok(file) = std::fs::read(path) else {
        return false;
    };
    if file == picture {
        return true;
    }
    // A clipboard DIB converted to PNG and the Snipping Tool file can use different encoders.
    if file.get(..24) != picture.get(..24) {
        return false;
    }
    let decode = |bytes: &[u8]| {
        image::load_from_memory_with_format(bytes, image::ImageFormat::Png)
            .map(|img| img.into_rgba8())
    };
    matches!((decode(&file), decode(picture)), (Ok(a), Ok(b)) if a == b)
}

struct ClipboardInputs {
    listed: Vec<PathBuf>,
    decoded: Option<(Vec<u8>, &'static str)>,
    source: PastedSource,
}

fn clipboard_inputs(item: &ClipboardItem) -> ClipboardInputs {
    let listed: Vec<PathBuf> = item
        .entries()
        .iter()
        .filter_map(|entry| match entry {
            ClipboardEntry::ExternalPaths(paths) => Some(paths.paths().iter().cloned()),
            _ => None,
        })
        .flatten()
        .collect();
    let decoded = item.entries().iter().find_map(|entry| match entry {
        ClipboardEntry::Image(picture) => picture_file(picture.format, &picture.bytes),
        _ => None,
    });
    let source = pasted_source(decoded.is_some(), &listed);
    ClipboardInputs {
        listed,
        decoded,
        source,
    }
}

fn clipboard_files(item: &ClipboardItem) -> Vec<PathBuf> {
    let ClipboardInputs {
        listed,
        decoded,
        source,
    } = clipboard_inputs(item);
    match source {
        PastedSource::Files => listed,
        PastedSource::Picture => {
            let Some((bytes, extension)) = decoded else {
                return listed;
            };
            let Some(dir) = scratch_dir() else {
                return listed;
            };
            let path = dir.join(format!("{PASTED_IMAGE}.{extension}"));
            if std::fs::write(&path, &bytes).is_ok() {
                // Snipping Tool offers one capture as both a PNG file and clipboard pixels.
                if listed.len() == 1
                    && listed[0].exists()
                    && listed[0]
                        .extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("png"))
                    && !same_png(&listed[0], &bytes)
                {
                    vec![listed[0].clone(), path]
                } else {
                    vec![path]
                }
            } else {
                listed
            }
        }
        PastedSource::Nothing => Vec::new(),
    }
}

impl Root {
    /// The longest message the account may send (server-enforced tier, never spoofed by `NoNitroUpsell`).
    pub(super) fn max_message_length(&self) -> usize {
        self.account_premium().max_message_length()
    }

    fn take_listed_for_image_editor(
        &mut self,
        purpose: super::image_crop::Purpose,
        listed: &[PathBuf],
        cx: &mut Context<Self>,
    ) -> bool {
        for path in listed {
            let ext = path
                .extension()
                .and_then(|e| e.to_str())
                .map(str::to_ascii_lowercase)
                .unwrap_or_default();
            if matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "gif" | "webp")
                && let Ok(bytes) = std::fs::read(path)
            {
                let name = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("pasted.png")
                    .to_owned();
                self.better_image_editor_take_bytes(purpose, name, bytes, cx);
                return true;
            }
        }
        false
    }

    /// Pastes a clipboard item. Pictures and files become pending uploads and the call returns true; text is left to
    /// the field (false), which inserts it as typed.
    pub(crate) fn paste_clipboard_item(
        &mut self,
        item: &ClipboardItem,
        cx: &mut Context<Self>,
    ) -> bool {
        if super::plugin_hooks::better_image_editor::on()
            && let Some(purpose) = self
                .image_crop
                .crop
                .as_ref()
                .map(|crop| crop.purpose)
                .or_else(|| self.image_crop.select.as_ref().map(|select| select.purpose))
        {
            let ClipboardInputs {
                listed,
                decoded,
                source,
            } = clipboard_inputs(item);
            match source {
                PastedSource::Picture => {
                    if let Some((bytes, extension)) = decoded {
                        self.better_image_editor_take_bytes(
                            purpose,
                            format!("{PASTED_IMAGE}.{extension}"),
                            bytes,
                            cx,
                        );
                        return true;
                    }
                    if !listed.is_empty() && self.take_listed_for_image_editor(purpose, &listed, cx)
                    {
                        return true;
                    }
                }
                PastedSource::Files => {
                    if self.take_listed_for_image_editor(purpose, &listed, cx) {
                        return true;
                    }
                }
                PastedSource::Nothing => {}
            }
        }
        // A read-only composer swallows the paste: nothing is attached and nothing is uploaded.
        if self.new_thread.is_none() && self.composer_disabled() {
            return true;
        }
        let files = clipboard_files(item);
        if files.is_empty() {
            return false;
        }
        if super::plugin_hooks::file_upload::auto_upload_pasted_enabled() {
            self.file_upload_start_paths(files, false, cx);
            return true;
        }
        self.attach_files(files, cx);
        true
    }

    /// Enter on a message over the limit: it stays in the field and the dialog opens. True when it was held back.
    pub(super) fn hold_too_long(&mut self, text: &str, cx: &mut Context<Self>) -> bool {
        if text.chars().count() <= self.max_message_length() {
            return false;
        }
        self.too_long = Some(text.to_owned());
        let held = text.to_owned();
        self.composer
            .update(cx, |composer, _| composer.set_text(&held));
        cx.notify();
        true
    }

    /// "Upload as File": the text goes up as `message.txt` and the field empties.
    pub(super) fn upload_text_as_file(&mut self, text: &str, cx: &mut Context<Self>) {
        self.too_long = None;
        if let Some(dir) = scratch_dir() {
            let path = dir.join(LONG_MESSAGE_FILE);
            if std::fs::write(&path, text).is_ok() {
                self.composer
                    .update(cx, |composer, _| composer.set_text(""));
                self.attach_files(vec![path], cx);
            }
        }
        cx.notify();
    }

    /// The composer's character count (module 246049 with the visibility rule of 263582): the remaining count shows
    /// from a tenth of the limit before it; a Nitro account also gets the wheel flair from 2001 characters on, and an
    /// account without Nitro gets the "Send longer messages" hint beside it.
    pub(super) fn length_counter(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let max = self.max_message_length();
        let length = self.composer.read(cx).text().chars().count();
        let counter = counter_state(
            length,
            max,
            self.premium().max_message_length() > MAX_LENGTH,
        )?;
        let remaining = counter.remaining;
        let hint = counter.upsell.then(|| {
            div()
                .mt(px(8.))
                .h(px(28.))
                .px(px(8.))
                .rounded(px(8.))
                .bg(color("--background-surface-highest"))
                .flex()
                .items_center()
                .gap(px(4.))
                .text_size(px(14.))
                .line_height(px(18.))
                .text_color(color("--text-default"))
                .child(super::icon("nitro_mark", 18., "--text-link"))
                .child("Send longer messages with ")
                .child(
                    div()
                        .text_color(color("--text-link"))
                        .child("Discord Nitro!"),
                )
        });
        Some(
            div()
                .absolute()
                .right(px(14.))
                .bottom(px(10.))
                .flex()
                .flex_col()
                .items_end()
                .child(
                    div()
                        .h(px(24.))
                        .flex()
                        .items_center()
                        .text_size(px(14.))
                        .line_height(px(18.))
                        .font_weight(FontWeight(600.))
                        // `premiumFlair`: the wheel, `--interactive-text-default`, 4px before the number.
                        .when(counter.flair, |row| {
                            row.child(div().mr(px(4.)).child(super::icon(
                                "nitro_wheel",
                                24.,
                                "--interactive-text-default",
                            )))
                        })
                        .text_color(color(if remaining >= 0 {
                            "--text-default"
                        } else {
                            "--text-feedback-critical"
                        }))
                        .child(remaining.to_string()),
                )
                .children(hint)
                .into_any_element(),
        )
    }

    pub(super) fn too_long_modal(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let text = self.too_long.clone()?;
        let max = self.max_message_length();
        let premium = max == MAX_LENGTH_PREMIUM;
        let mut subtitle = div().flex().flex_col().gap(px(8.)).child(format!(
            "You\u{2019}ve hit the {max} character count limit."
        ));
        if !premium {
            subtitle = subtitle.child(
                div()
                    .font_weight(FontWeight(400.))
                    .text_color(color("--text-default"))
                    .child("Speak your mind with 2x longer messages, send larger file uploads, ")
                    .child(
                        div()
                            .id("too-long-learn-more")
                            .cursor_pointer()
                            .text_color(color("--text-link"))
                            .child("and more with Discord Nitro!")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.too_long = None;
                                this.open_nitro(cx);
                            })),
                    ),
            );
        }
        let mut buttons = vec![modal::button(
            "too-long-upload",
            "Upload as File",
            Tone::Secondary,
            move |this, _, cx| this.upload_text_as_file(&text, cx),
        )];
        if !premium {
            buttons.push(modal::button(
                "too-long-nitro",
                "Get Nitro",
                Tone::Primary,
                |this, _, cx| {
                    this.too_long = None;
                    this.open_nitro(cx);
                },
            ));
        }
        Some(modal::render(
            Spec {
                id: "too-long-modal",
                title: "Your message is too long...".into(),
                subtitle: Some(subtitle.into_any_element()),
                body: None,
                buttons,
                close: Box::new(|this, _, _| this.too_long = None),
            },
            cx,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snipping_tool_pastes_one_image_in_either_format_order() {
        let dir = super::scratch_dir().unwrap();
        let path = dir.join("capture.png");
        let image = image::RgbaImage::from_pixel(8, 8, image::Rgba([20, 80, 160, 255]));
        image.save(&path).unwrap();
        for reversed in [false, true] {
            let mut buf = std::io::Cursor::new(Vec::new());
            image.write_to(&mut buf, image::ImageFormat::Bmp).unwrap();
            let mut item = gpui::ClipboardItem::new_image(&gpui::Image::from_bytes(
                gpui::ImageFormat::Bmp,
                buf.into_inner(),
            ));
            item.entries
                .push(gpui::ClipboardEntry::ExternalPaths(gpui::ExternalPaths(
                    vec![path.clone()].into(),
                )));
            if reversed {
                item.entries.reverse();
            }
            let files = super::clipboard_files(&item);
            assert_eq!(files.len(), 1);
            assert_eq!(files[0].file_name().unwrap(), "image.png");
            assert_eq!(image::open(&files[0]).unwrap().into_rgba8(), image);
            let parent = files[0].parent().unwrap();
            std::fs::remove_file(&files[0]).unwrap();
            std::fs::remove_dir(parent).unwrap();
        }
        let distinct = image::RgbaImage::from_pixel(8, 8, image::Rgba([1u8, 2, 3, 255]));
        let mut buf = std::io::Cursor::new(Vec::new());
        distinct
            .write_to(&mut buf, image::ImageFormat::Png)
            .unwrap();
        assert!(!super::same_png(&path, buf.get_ref()));
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn the_counter_shows_a_tenth_of_the_limit_before_it_for_every_tier() {
        // No Nitro: 2000, shown from 1800 on, with the hint.
        assert_eq!(counter_state(1799, 2000, false), None);
        let near = counter_state(1800, 2000, false).unwrap();
        assert_eq!(
            (near.remaining, near.flair, near.upsell),
            (200, false, true)
        );
        let over = counter_state(2005, 2000, false).unwrap();
        assert_eq!(over.remaining, -5);
        // Nitro: 4000, shown from 2001 on with the wheel, and from 3600 on without it needing 2000.
        assert_eq!(counter_state(2000, 4000, true), None);
        let flair = counter_state(2001, 4000, true).unwrap();
        assert_eq!(
            (flair.remaining, flair.flair, flair.upsell),
            (1999, true, false)
        );
        let near = counter_state(3700, 4000, true).unwrap();
        assert!(near.flair && !near.upsell);
        let over = counter_state(4001, 4000, true).unwrap();
        assert_eq!((over.remaining, over.flair), (-1, false));
        // At the limit: "0", not critical.
        assert_eq!(counter_state(2000, 2000, false).unwrap().remaining, 0);
    }

    #[test]
    fn one_paste_picks_one_source() {
        let png = vec![PathBuf::from("C:/t/3f2a.png")];
        let two_pngs = vec![PathBuf::from("a.png"), PathBuf::from("b.png")];
        let doc = vec![PathBuf::from("C:/t/report.pdf")];
        let mixed = vec![PathBuf::from("a.png"), PathBuf::from("b.pdf")];
        // Snipping Tool: bitmap plus its temporary file is one picture.
        assert_eq!(pasted_source(true, &png), PastedSource::Picture);
        // Copying multiple image files with a preview bitmap keeps all copied files.
        assert_eq!(pasted_source(true, &two_pngs), PastedSource::Files);
        // Picture alone.
        assert_eq!(pasted_source(true, &[]), PastedSource::Picture);
        // Explorer copy: files only, an image file keeps its own name.
        assert_eq!(pasted_source(false, &png), PastedSource::Files);
        // A non-image file beside a preview bitmap is still the file.
        assert_eq!(pasted_source(true, &doc), PastedSource::Files);
        assert_eq!(pasted_source(true, &mixed), PastedSource::Files);
        // Text only: nothing to attach, the field pastes it.
        assert_eq!(pasted_source(false, &[]), PastedSource::Nothing);
    }

    #[test]
    fn a_png_is_kept_and_a_bitmap_becomes_a_png() {
        let mut png = Vec::new();
        image::DynamicImage::new_rgba8(2, 2)
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        let (bytes, extension) = picture_file(ImageFormat::Png, &png).unwrap();
        assert_eq!((bytes, extension), (png.clone(), "png"));
        let mut bmp = Vec::new();
        image::DynamicImage::new_rgb8(2, 2)
            .write_to(&mut std::io::Cursor::new(&mut bmp), image::ImageFormat::Bmp)
            .unwrap();
        let (converted, extension) = picture_file(ImageFormat::Bmp, &bmp).unwrap();
        assert_eq!(extension, "png");
        assert_eq!(&converted[1..4], b"PNG");
        assert!(picture_file(ImageFormat::Bmp, b"not a picture").is_none());
    }
}
