//! Files waiting to be sent: the composer's upload area (`channelAttachmentArea_iH8bsl`, cards `upload_JyxBSo`,
//! action bar `wrapper_Z0MHyc`) and file kinds (`I` in module 453771). Sizes from
//! `design/dom/channel/attaching-darker-cozy.json`.

use super::{Root, color, icon};
use dc_proto::pin;
use gpui::{
    AnyElement, Bounds, BoxShadow, Context, DispatchPhase, ExternalPaths, FontWeight,
    HitboxBehavior, Image, ImageFormat, IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, PathPromptOptions, ScrollHandle, SharedString, canvas, div, fill, hsla, img,
    point, prelude::*, px, rgb, size,
};
use std::path::PathBuf;
use std::sync::Arc;

/// `h` in module 453771, in order: the first rule that matches decides. Type rules test the MIME type, name rules
/// the lower-cased file name.
pub(super) fn file_kind(name: &str, mime: Option<&str>) -> &'static str {
    let name = name.to_lowercase();
    let ends = |extensions: &[&str]| {
        extensions
            .iter()
            .any(|extension| name.ends_with(&format!(".{extension}")))
    };
    if let Some(mime) = mime {
        if mime.starts_with("image/vnd.adobe.photoshop") {
            return "photoshop";
        }
        if mime.starts_with("image/svg+xml") {
            return "webcode";
        }
        if mime.starts_with("image/") {
            return "image";
        }
        if mime.starts_with("video/") {
            return "video";
        }
    }
    if name.is_empty() {
        return "unknown";
    }
    if ends(&["pdf"]) {
        "acrobat"
    } else if name.contains(".ae") {
        "ae"
    } else if ends(&["sketch"]) {
        "sketch"
    } else if ends(&["ai"]) {
        "ai"
    } else if ends(&["rar", "zip", "7z", "tar", "tar.gz"]) {
        "archive"
    } else if ends(&[
        "c++",
        "cpp",
        "cc",
        "c",
        "h",
        "hpp",
        "mm",
        "m",
        "json",
        "js",
        "ts",
        "rb",
        "rake",
        "py",
        "asm",
        "fs",
        "pyc",
        "dtd",
        "cgi",
        "bat",
        "rss",
        "java",
        "graphml",
        "idb",
        "lua",
        "o",
        "gml",
        "prl",
        "sls",
        "conf",
        "cmake",
        "make",
        "sln",
        "vbe",
        "cxx",
        "wbf",
        "vbs",
        "r",
        "wml",
        "php",
        "bash",
        "applescript",
        "fcgi",
        "yaml",
        "ex",
        "exs",
        "sh",
        "ml",
        "actionscript",
    ]) {
        "code"
    } else if ends(&[
        "txt", "rtf", "doc", "docx", "md", "pages", "ppt", "pptx", "pptm", "key", "log",
    ]) {
        "document"
    } else if ends(&["xls", "xlsx", "numbers", "csv"]) {
        "spreadsheet"
    } else if ends(&["html", "xhtml", "htm", "xml", "xsd", "css", "styl"]) {
        "webcode"
    } else if ends(&["mp3", "ogg", "opus", "wav", "aiff", "flac"]) {
        "audio"
    } else {
        "unknown"
    }
}

/// The `icon_sBdlOA` background of each kind, served from the web app's assets.
pub(super) fn kind_icon(kind: &str) -> &'static str {
    match kind {
        "video" => "98178bd2173d947a.svg",
        "acrobat" => "a42338c030af6d9c.svg",
        "ae" => "88b289225ff6142a.svg",
        "sketch" => "c9f0992f0ab98d49.svg",
        "ai" => "93636da24d7ab467.svg",
        "archive" => "f89b66e97ea52ba7.svg",
        "code" => "f4bad77442422ded.svg",
        "document" => "9ebe3ef63aafee84.svg",
        "photoshop" | "ps" => "1084490cf680dd7c.svg",
        "spreadsheet" => "b8ca4488a6d443bc.svg",
        "webcode" => "6e688b0c124e0ca8.svg",
        "audio" => "a6db1d05d35f13d0.svg",
        _ => "94660b205108a49f.svg",
    }
}

pub(super) fn kind_icon_key(kind: &str) -> String {
    format!("filekind:{kind}")
}

pub(super) fn kind_icon_url(kind: &str) -> String {
    format!("{}/assets/{}", pin::WEBAPP_ORIGIN, kind_icon(kind))
}

fn mime_of(path: &std::path::Path) -> Option<&'static str> {
    let extension = path.extension()?.to_str()?.to_lowercase();
    Some(match extension.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        "svg" => "image/svg+xml",
        "psd" => "image/vnd.adobe.photoshop",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "mov" => "video/quicktime",
        _ => return None,
    })
}

pub(crate) struct Pending {
    pub path: PathBuf,
    pub name: String,
    pub(crate) kind: &'static str,
    preview: Option<Arc<Image>>,
    /// The picture's own size, for fitting it into the card.
    picture: Option<(u32, u32)>,
    /// The picture as a card shows it under the spoiler mark: blurred, over the spoiler background.
    blurred: Option<Arc<Image>>,
    /// The alt text set in Modify Attachment.
    pub description: Option<String>,
    /// Not in the pinned client: the card's AnonymiseFileNames switch, `None` until pressed (`plugin_hooks.rs`).
    pub anonymise: Option<bool>,
}

/// The accessible name of an upload card's picture (module 914905): `8TRAzR` with the alt text, else `lXoOEZ`; a
/// file without a name is "uploaded image" (`lduvqL`).
pub(super) fn media_label(name: &str, alt: Option<&str>) -> String {
    let file = if name.is_empty() {
        dc_intl::t("lduvqL").to_owned()
    } else {
        name.to_owned()
    };
    match alt.filter(|alt| !alt.is_empty()) {
        Some(alt) => dc_intl::t!("8TRAzR", filename = file, alt = alt).to_string(),
        None => dc_intl::t!("lXoOEZ", filename = file).to_string(),
    }
}

/// The prefix that marks an attachment as a spoiler (`SPOILER_` in module 453771).
pub(super) const SPOILER_PREFIX: &str = "SPOILER_";

/// The name with the spoiler mark switched: added when absent, taken off when present.
pub(super) fn toggle_spoiler(name: &str) -> String {
    match name.strip_prefix(SPOILER_PREFIX) {
        Some(plain) => plain.to_owned(),
        None => format!("{SPOILER_PREFIX}{name}"),
    }
}

impl Pending {
    pub(super) fn from_upload(upload: crate::net::Upload) -> Option<Self> {
        let mut pending = Self::new(upload.path)?;
        pending.name = upload.name;
        pending.description = upload.description;
        Some(pending)
    }

    pub(super) fn new(path: PathBuf) -> Option<Self> {
        let name = path.file_name()?.to_string_lossy().into_owned();
        let mime = mime_of(&path);
        let kind = file_kind(&name, mime);
        let mut blurred = None;
        let (preview, picture) = if kind == "image" {
            let bytes = std::fs::read(&path).ok()?;
            let decoded = image::load_from_memory(&bytes).ok();
            let size = decoded
                .as_ref()
                .map(|decoded| (decoded.width(), decoded.height()));
            blurred = decoded.as_ref().and_then(spoiler_bake);
            let format = match mime {
                Some("image/jpeg") => ImageFormat::Jpeg,
                Some("image/gif") => ImageFormat::Gif,
                Some("image/webp") => ImageFormat::Webp,
                Some("image/bmp") => ImageFormat::Bmp,
                _ => ImageFormat::Png,
            };
            (Some(Arc::new(Image::from_bytes(format, bytes))), size)
        } else {
            (None, None)
        };
        Some(Self {
            path,
            name,
            kind,
            preview,
            picture,
            blurred,
            description: None,
            anonymise: None,
        })
    }

    /// The picture and the size it is drawn at in Modify Attachment: its own size, at most 150 tall and the 430px
    /// column less 2 x 16 wide (`imageFilePreviewImg_TLgD1o`).
    pub(super) fn preview_image(&self) -> Option<(Arc<Image>, f32, f32)> {
        let (width, height) = (self.picture?.0 as f32, self.picture?.1 as f32);
        let scale = (398. / width).min(150. / height).min(1.);
        Some((self.preview.clone()?, width * scale, height * scale))
    }

    /// Not in the pinned client: the card as PreviewMessage's preview shows it (`plugin_hooks/preview_message.rs`).
    pub(in crate::ui) fn preview_file(&self) -> super::plugin_hooks::PreviewFile {
        super::plugin_hooks::PreviewFile {
            name: self.name.clone(),
            size: std::fs::metadata(&self.path).map_or(0, |meta| meta.len()),
            content_type: mime_of(&self.path),
            picture: self.picture,
        }
    }

    /// Not in the pinned client: the card's picture for PreviewMessage's preview.
    pub(in crate::ui) fn preview_picture(&self) -> Option<Arc<Image>> {
        self.preview.clone()
    }

    pub fn is_spoiler(&self) -> bool {
        self.name.starts_with(SPOILER_PREFIX)
    }

    /// What the message sends for this card.
    pub fn upload(self) -> crate::net::Upload {
        // Not in the pinned client: AnonymiseFileNames renames the file as it is sent (`plugin_hooks.rs`);
        // FixFileExtensions remaps extensions when AnonymiseFileNames is off.
        let name = super::plugin_hooks::anonymised_name(&self.name, self.anonymise)
            .unwrap_or_else(|| super::plugin_hooks::fix_file_extension(&self.name));
        crate::net::Upload {
            path: self.path,
            name,
            description: self.description,
            is_clip: false,
            clip: None,
        }
    }
}

/// The spoiler cover of a picture: the picture fitted to the card's media box, blurred with a 28px radius and laid at
/// 28% over `--__spoiler-background-color--hidden` (oklab 0.516 0.0027 -0.0139, rgb 102 103 112). The radius and the
/// share are fitted to the pixels of `design/golden/windows/upload/row-image-spoiler` (mean error under 2 levels).
fn spoiler_bake(decoded: &image::DynamicImage) -> Option<Arc<Image>> {
    const COVER: [f32; 3] = [102., 103., 112.];
    const SHARE: f32 = 0.28;
    let (width, height) = fitted((decoded.width(), decoded.height()));
    let small = decoded
        .resize_exact(
            width.round().max(1.) as u32,
            height.round().max(1.) as u32,
            image::imageops::FilterType::Triangle,
        )
        .to_rgba8();
    let mut blurred = image::imageops::blur(&small, 28.);
    for pixel in blurred.pixels_mut() {
        for (channel, cover) in pixel.0.iter_mut().zip(COVER) {
            *channel = (cover * (1. - SHARE) + f32::from(*channel) * SHARE).round() as u8;
        }
        pixel.0[3] = 255;
    }
    let mut png = Vec::new();
    image::DynamicImage::ImageRgba8(blurred)
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .ok()?;
    Some(Arc::new(Image::from_bytes(ImageFormat::Png, png)))
}

/// What follows the last card in the row: the action bar hangs 15px past the card's edge and counts as content
/// (`design/dom/upload/row-three-scroll`: the bar of the last card ends at 1111, the row starts at 384).
const ROW_TAIL: f32 = 15.;

/// The scrollable width of a row of `count` cards (`upload_JyxBSo` 218 wide, 24 apart, 10 in front).
fn row_content_width(count: usize) -> f32 {
    10. + count as f32 * 218. + count.saturating_sub(1) as f32 * 24. + ROW_TAIL
}

/// `scrollbarGhost_s8JExU`: a 14px interactive bar under the row whose track (8% black) and thumb (40% black) keep a
/// 3px margin (module 415695's CSS). Supports clicking anywhere on the track and dragging the thumb directly.
fn upload_scrollbar(handle: ScrollHandle) -> impl IntoElement {
    use std::cell::RefCell;
    thread_local! {
        static DRAG_GRAB: RefCell<Option<f32>> = const { RefCell::new(None) };
    }
    canvas(
        |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
        move |bounds, hitbox, window, _| {
            let max = f32::from(handle.max_offset().x);
            if max <= 0.5 {
                return;
            }
            let track = Bounds::new(
                point(bounds.left() + px(3.), bounds.top() + px(3.)),
                size((bounds.size.width - px(6.)).max(px(1.)), px(8.)),
            );
            let track_w = f32::from(track.size.width);
            let viewport = f32::from(bounds.size.width);
            let thumb_w = (track_w * (viewport / (viewport + max)))
                .max(40.)
                .min(track_w);
            let travel = (track_w - thumb_w).max(0.);
            let scrolled = (-f32::from(handle.offset().x) / max).clamp(0., 1.);
            let thumb_local = travel * scrolled;
            let current_view = window.current_view();

            {
                let handle = handle.clone();
                let hitbox = hitbox.clone();
                window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                    if phase != DispatchPhase::Bubble
                        || event.button != MouseButton::Left
                        || !hitbox.is_hovered(window)
                    {
                        return;
                    }
                    let local_x = f32::from(event.position.x - track.left());
                    let grab = if local_x >= thumb_local && local_x <= thumb_local + thumb_w {
                        local_x - thumb_local
                    } else {
                        let desired = (local_x - thumb_w / 2.).clamp(0., travel);
                        let target = if travel > 0.5 {
                            (desired / travel) * max
                        } else {
                            0.
                        };
                        handle.set_offset(point(px(-target), handle.offset().y));
                        thumb_w / 2.
                    };
                    DRAG_GRAB.with(|slot| *slot.borrow_mut() = Some(grab));
                    cx.stop_propagation();
                    cx.notify(current_view);
                });
            }

            {
                let handle = handle.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                    if phase != DispatchPhase::Bubble {
                        return;
                    }
                    let grab = DRAG_GRAB.with(|slot| *slot.borrow());
                    if let Some(grab) = grab {
                        if event.pressed_button == Some(MouseButton::Left) {
                            let local_x = f32::from(event.position.x - track.left());
                            let desired = (local_x - grab).clamp(0., travel);
                            let target = if travel > 0.5 {
                                (desired / travel) * max
                            } else {
                                0.
                            };
                            handle.set_offset(point(px(-target), handle.offset().y));
                        } else {
                            DRAG_GRAB.with(|slot| *slot.borrow_mut() = None);
                        }
                        cx.stop_propagation();
                        cx.notify(current_view);
                    }
                });
            }

            window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                if phase == DispatchPhase::Bubble && event.button == MouseButton::Left {
                    let ended = DRAG_GRAB.with(|slot| slot.borrow_mut().take().is_some());
                    if ended {
                        cx.notify(current_view);
                    }
                }
            });

            let dragging = DRAG_GRAB.with(|slot| slot.borrow().is_some());
            let thumb_alpha = if dragging || hitbox.is_hovered(window) {
                0.55
            } else {
                0.4
            };
            window.paint_quad(fill(track, hsla(0., 0., 0., 0.12)).corner_radii(px(4.)));
            window.paint_quad(
                fill(
                    Bounds::new(
                        point(track.left() + px(thumb_local), track.top()),
                        size(px(thumb_w), px(8.)),
                    ),
                    hsla(0., 0., 0., thumb_alpha),
                )
                .corner_radii(px(4.)),
            );
        },
    )
    .cursor_pointer()
    .mr(px(12.))
    .h(px(14.))
}

/// The 200px media box of a card: a picture fitted to its width, centred above the name.
fn fitted(picture: (u32, u32)) -> (f32, f32) {
    let (width, height) = (picture.0 as f32, picture.1 as f32);
    let scale = (200. / width).min(174. / height);
    (width * scale, height * scale)
}

struct VideoPreview {
    preview: Arc<Image>,
    size: (u32, u32),
    blurred: Option<Arc<Image>>,
}

fn decode_video_preview(path: &std::path::Path) -> Option<VideoPreview> {
    const MAX_PREVIEW_FILE_BYTES: u64 = 256 * 1024 * 1024;
    let meta = std::fs::metadata(path).ok()?;
    if meta.len() == 0 || meta.len() > MAX_PREVIEW_FILE_BYTES {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    let rgba = crate::video_clip::mp4_first_frame_rgba(&bytes)?;
    let size = (rgba.width(), rgba.height());
    let decoded = image::DynamicImage::ImageRgba8(rgba);
    let blurred = spoiler_bake(&decoded);
    let (fw, fh) = fitted(size);
    let thumb = decoded.resize_exact(
        (fw.round().max(1.) as u32).saturating_mul(2),
        (fh.round().max(1.) as u32).saturating_mul(2),
        image::imageops::FilterType::Triangle,
    );
    let mut png = Vec::new();
    thumb
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .ok()?;
    Some(VideoPreview {
        preview: Arc::new(Image::from_bytes(ImageFormat::Png, png)),
        size,
        blurred,
    })
}

pub(super) fn file_sizes(paths: &[PathBuf]) -> Vec<u64> {
    paths
        .iter()
        .filter_map(|path| std::fs::metadata(path).ok())
        .filter(|meta| meta.is_file())
        .map(|meta| meta.len())
        .collect()
}

impl Root {
    fn build_pending_batch(&mut self, paths: Vec<PathBuf>) -> (Vec<Pending>, Vec<PathBuf>) {
        let mut built = Vec::new();
        let mut video_paths = Vec::new();
        for path in paths {
            if let Some(pending) = Pending::new(path) {
                // The art of the kind also draws the card of the message that sends this file.
                self.request_image(kind_icon_key(pending.kind), kind_icon_url(pending.kind));
                if pending.kind == "video" && pending.preview.is_none() {
                    video_paths.push(pending.path.clone());
                }
                built.push(pending);
            }
        }
        (built, video_paths)
    }

    fn spawn_video_previews(
        &self,
        video_paths: Vec<PathBuf>,
        target_channel: Option<dc_state::Id>,
        cx: &mut Context<Self>,
    ) {
        for path in video_paths {
            cx.spawn(async move |this, cx| {
                let worker_path = path.clone();
                let decoded = cx
                    .background_executor()
                    .spawn(async move { decode_video_preview(&worker_path) })
                    .await;
                if let Some(decoded) = decoded {
                    let _ = this.update(cx, |root, cx| {
                        root.sync_channel_attachments();
                        let apply = |list: &mut Vec<Pending>| -> bool {
                            let mut changed = false;
                            for item in list {
                                if item.path == path && item.preview.is_none() {
                                    item.preview = Some(decoded.preview.clone());
                                    item.picture = Some(decoded.size);
                                    item.blurred = decoded.blurred.clone();
                                    changed = true;
                                }
                            }
                            changed
                        };
                        let mut updated = false;
                        if root.channel == target_channel {
                            updated |= apply(&mut root.pending_files);
                        } else if let Some(ch) = target_channel
                            && let Some(stored) = root.composer_draft.pending_files_for_mut(ch)
                        {
                            let _ = apply(stored);
                        }
                        for side in root.side_views_mut() {
                            updated |= apply(&mut side.draft.pending_files);
                        }
                        if updated {
                            cx.notify();
                        }
                    });
                }
            })
            .detach();
        }
    }

    fn attach_files_for_inactive_channel(
        &mut self,
        channel: dc_state::Id,
        guild: Option<dc_state::Id>,
        paths: Vec<PathBuf>,
        cx: &mut Context<Self>,
    ) {
        let paths = super::plugin_hooks::auto_zipper::prepare_paths(paths);
        let sizes = file_sizes(&paths);
        let existing = self.composer_draft.pending_files_for(channel).len();
        if self.refuse_upload_for(&sizes, existing, guild) {
            cx.notify();
            return;
        }
        let (built, video_paths) = self.build_pending_batch(paths);
        self.composer_draft
            .pending_files_entry(channel)
            .extend(built);
        self.spawn_video_previews(video_paths, Some(channel), cx);
        cx.notify();
    }

    pub(crate) fn attach_files(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        self.sync_channel_attachments();
        if super::plugin_hooks::better_image_editor::on()
            && let Some(purpose) = self
                .image_crop
                .crop
                .as_ref()
                .map(|crop| crop.purpose)
                .or_else(|| self.image_crop.select.as_ref().map(|select| select.purpose))
        {
            for path in &paths {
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
                        .unwrap_or("dropped.png")
                        .to_owned();
                    self.better_image_editor_take_bytes(purpose, name, bytes, cx);
                    return;
                }
            }
        }
        // Not in the pinned client: AutoZipper packs listed extensions and dropped folders.
        let paths = super::plugin_hooks::auto_zipper::prepare_paths(paths);
        if super::plugin_hooks::file_upload::should_intercept_paths(
            &paths,
            self.current_upload_limit(),
        ) {
            self.file_upload_start_paths(paths, false, cx);
            return;
        }
        // A batch the official client refuses (empty, over the limit, too many) adds none of its files.
        let sizes = file_sizes(&paths);
        if self.refuse_upload(&sizes) {
            cx.notify();
            return;
        }
        let (built, video_paths) = self.build_pending_batch(paths);
        self.pending_files.extend(built);
        self.spawn_video_previews(video_paths, self.channel, cx);
        cx.notify();
    }

    /// The attach button: the system file dialog, several files allowed.
    pub(super) fn pick_files(&mut self, cx: &mut Context<Self>) {
        self.sync_channel_attachments();
        let target_channel = self.channel;
        let target_guild = self.guild;
        let target_user = self.stores.current_user.as_ref().map(|user| user.id);
        let picked = super::native_dialog::open_paths(
            PathPromptOptions {
                files: true,
                directories: false,
                multiple: true,
                prompt: None,
            },
            super::native_dialog::ALL_FILTERS,
            cx,
        );
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = picked.await {
                let _ = this.update(cx, |this, cx| {
                    this.sync_channel_attachments();
                    let current_user = this.stores.current_user.as_ref().map(|user| user.id);
                    if target_user.is_some() && current_user != target_user {
                        return;
                    }
                    if this.channel == target_channel {
                        this.attach_files(paths, cx);
                    } else if let Some(channel) = target_channel {
                        this.attach_files_for_inactive_channel(channel, target_guild, paths, cx);
                    }
                });
            }
        })
        .detach();
    }

    pub(super) fn on_drop_files(&mut self, paths: &ExternalPaths, cx: &mut Context<Self>) {
        self.attach_files(paths.paths().to_vec(), cx);
    }

    fn upload_card(&self, index: usize, pending: &Pending, cx: &mut Context<Self>) -> AnyElement {
        let media = match (&pending.preview, pending.picture) {
            (Some(preview), Some(picture)) => {
                let (width, height) = fitted(picture);
                let cover = pending
                    .is_spoiler()
                    .then(|| pending.blurred.clone())
                    .flatten();
                let shown = cover.clone().unwrap_or_else(|| preview.clone());
                let preview_for_lightbox = preview.clone();
                let filename_for_lightbox = pending.name.clone();
                let has_alt = pending
                    .description
                    .as_deref()
                    .is_some_and(|d| !d.trim().is_empty());
                let is_spoiler = pending.is_spoiler();
                div()
                    .flex_1()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        div()
                            .id(SharedString::from(format!("upload-media-{index}")))
                            // Module 914905: "Open expanded image view for {filename}", or "... with description
                            // {alt}" when the file has alt text. Clicking opens the plain local media viewer.
                            .aria_label(media_label(&pending.name, pending.description.as_deref()))
                            .w(px(width))
                            .h(px(height))
                            .rounded(px(8.))
                            .bg(color("--background-mod-subtle"))
                            .relative()
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.open_local_picture(
                                    format!("{index}-{}", filename_for_lightbox),
                                    preview_for_lightbox.clone(),
                                    filename_for_lightbox.clone(),
                                    picture,
                                    cx,
                                );
                            }))
                            .child(img(shown).w(px(width)).h(px(height)).rounded(px(8.)))
                            // `QEW81z` "Alt" badge when alt description is set (`914905`).
                            .when(has_alt && cover.is_none(), |this| {
                                this.child(
                                    div()
                                        .absolute()
                                        .bottom(px(6.))
                                        .left(px(6.))
                                        .px(px(6.))
                                        .py(px(2.))
                                        .rounded(px(4.))
                                        .bg(hsla(0., 0., 0., 0.72))
                                        .text_size(px(11.))
                                        .font_weight(FontWeight(700.))
                                        .text_color(color("--white"))
                                        .child(dc_intl::t("QEW81z")),
                                )
                            })
                            // `F+x38C` "Spoiler" badge when marked spoiler without blur cover.
                            .when(is_spoiler && cover.is_none(), |this| {
                                this.child(
                                    div()
                                        .absolute()
                                        .top(px(6.))
                                        .left(px(6.))
                                        .px(px(6.))
                                        .py(px(2.))
                                        .rounded(px(4.))
                                        .bg(hsla(0., 0., 0., 0.72))
                                        .text_size(px(11.))
                                        .font_weight(FontWeight(700.))
                                        .text_color(color("--white"))
                                        .child(dc_intl::t("F+x38C")),
                                )
                            })
                            // `spoilerWarning_0_7_Rr`: a 20px-radius pill (60% black, padding 8 by 12) centred on the cover.
                            .when(cover.is_some(), |this| {
                                this.child(
                                    div()
                                        .absolute()
                                        .top_0()
                                        .left_0()
                                        .size_full()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .child(
                                            div()
                                                .px(px(12.))
                                                .py(px(8.))
                                                .rounded(px(20.))
                                                .bg(hsla(0., 0., 0., 0.6))
                                                .text_size(px(15.))
                                                .line_height(px(15.))
                                                .font_weight(FontWeight(600.))
                                                .text_color(rgb(0xe4e4e6))
                                                .child(dc_intl::t("F+x38C").to_uppercase()),
                                        ),
                                )
                            }),
                    )
                    .into_any_element()
            }
            _ => {
                let icon_image = self.images.get(&kind_icon_key(pending.kind)).cloned();
                div()
                    .h(px(144.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .children(icon_image.map(|picture| img(picture).w(px(72.)).h(px(96.))))
                    .into_any_element()
            }
        };
        let action = |id: String, name: &str, tint: &str| {
            div()
                .id(SharedString::from(id))
                .size(px(32.))
                .p(px(4.))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(|style| style.bg(color("--interactive-background-hover")))
                .child(icon(name, 20., tint))
        };
        div()
            .relative()
            .flex_none()
            .w(px(218.))
            .h(px(218.))
            .p(px(8.))
            .rounded(px(8.))
            .border_1()
            .border_color(color("--border-normal"))
            .bg(color("--background-surface-high"))
            .shadow(vec![BoxShadow {
                color: hsla(0., 0., 0., 0.14),
                offset: point(px(0.), px(1.)),
                blur_radius: px(4.),
                spread_radius: px(0.),
                inset: false,
            }])
            .child(
                div()
                    .size_full()
                    .flex()
                    .flex_col()
                    .child(media)
                    .when(pending.preview.is_none(), |this| this.child(div().flex_1()))
                    .child(
                        div()
                            .h(px(26.))
                            .pt(px(8.))
                            .text_size(px(14.))
                            .line_height(px(18.))
                            .text_color(color("--text-default"))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(
                                pending
                                    .name
                                    .strip_prefix(SPOILER_PREFIX)
                                    .unwrap_or(&pending.name)
                                    .to_owned(),
                            ),
                    ),
            )
            // `actionBar_JyxBSo`: pinned to the corner and pushed out by a quarter of its size.
            .child(
                div()
                    .absolute()
                    .top(px(-1.))
                    .right(px(-17.))
                    .h(px(34.))
                    .items_center()
                    .rounded(px(4.))
                    .bg(color("--background-surface-highest"))
                    .border_1()
                    .border_color(hsla(0., 0., 1., 0.08))
                    .flex()
                    // Not in the pinned client: AnonymiseFileNames' switch, first in the bar (`plugin_hooks.rs`).
                    .children(super::plugin_hooks::anonymise_default().map(|default| {
                        let on = pending.anonymise.unwrap_or(default);
                        action(
                            format!("upload-anonymise-{index}"),
                            if on {
                                "plugin_anon_on"
                            } else {
                                "plugin_anon_off"
                            },
                            "--interactive-text-default",
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(pending) = this.pending_files.get_mut(index) {
                                pending.anonymise = Some(!on);
                            }
                            cx.notify();
                        }))
                    }))
                    .child(
                        self.with_tip(
                            format!("upload-spoiler-tip-{index}"),
                            super::tooltip::Tip::body(
                                super::tooltip::Body::Text(dc_intl::t("cuurzA").into()),
                                super::tooltip::Side::Top,
                            ),
                            action(
                                format!("upload-spoiler-{index}"),
                                // The eye becomes the slashed eye while the card is a spoiler.
                                if pending.is_spoiler() {
                                    "eye_slash"
                                } else {
                                    "upload_spoiler"
                                },
                                "--interactive-text-default",
                            )
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    if let Some(pending) = this.pending_files.get_mut(index) {
                                        pending.name = toggle_spoiler(&pending.name);
                                    }
                                    cx.notify();
                                },
                            )),
                            cx,
                        ),
                    )
                    .child(
                        self.with_tip(
                            format!("upload-modify-tip-{index}"),
                            super::tooltip::Tip::body(
                                super::tooltip::Body::Text(dc_intl::t("Y8ujqr").into()),
                                super::tooltip::Side::Top,
                            ),
                            action(
                                format!("upload-modify-{index}"),
                                "upload_modify",
                                "--interactive-text-default",
                            )
                            .on_click(cx.listener(
                                move |this, _, window, cx| {
                                    this.open_modify_attachment(index, window, cx)
                                },
                            )),
                            cx,
                        ),
                    )
                    .children(
                        (super::plugin_hooks::remix_revived::on() && pending.kind == "image").then(
                            || {
                                let path_clone = pending.path.clone();
                                self.with_tip(
                                    format!("upload-remix-tip-{index}"),
                                    super::tooltip::Tip::body(
                                        super::tooltip::Body::Text("Remix Image".into()),
                                        super::tooltip::Side::Top,
                                    ),
                                    action(
                                        format!("upload-remix-{index}"),
                                        "clips_pencil",
                                        "--interactive-text-default",
                                    )
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.open_remix_from_path(
                                            path_clone.clone(),
                                            Some(index),
                                            cx,
                                        );
                                    })),
                                    cx,
                                )
                            },
                        ),
                    )
                    .child(
                        self.with_tip(
                            format!("upload-remove-tip-{index}"),
                            super::tooltip::Tip::body(
                                super::tooltip::Body::Text(dc_intl::t("vN7REz").into()),
                                super::tooltip::Side::Top,
                            ),
                            action(
                                format!("upload-remove-{index}"),
                                "upload_remove",
                                "--control-critical-secondary-text-default",
                            )
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    if index < this.pending_files.len() {
                                        this.pending_files.remove(index);
                                        this.on_pending_file_removed(index);
                                    }
                                    cx.notify();
                                },
                            )),
                            cx,
                        ),
                    ),
            )
            .into_any_element()
    }

    pub(super) fn upload_area(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        // Module 102077 (`ChannelAttachmentArea` + `j` emptyOption_GdswDh):
        // when a slash command is active with ATTACHMENT (11) options, render one slot card per
        // active attachment option (`IJyOUf` / `JJzx48`, dashed 200x200 card, top-right option
        // name badge, or filled `"{name}: {filename}"` preview).
        let slash_attachment_cards = self.slash_attachment_option_cards(cx);
        let staged = self.staged_sticker_card(cx);
        if slash_attachment_cards.is_empty() && self.pending_files.is_empty() && staged.is_none() {
            return None;
        }
        let cards: Vec<AnyElement> = if !slash_attachment_cards.is_empty() {
            slash_attachment_cards
        } else {
            self.pending_files
                .iter()
                .enumerate()
                .map(|(index, pending)| self.upload_card(index, pending, cx))
                .chain(staged)
                .collect()
        };
        let handle = self.upload_scroll.clone();
        let count = cards.len();
        let viewport = handle.bounds().size.width;
        let overflows = viewport > px(0.) && px(row_content_width(count)) > viewport;
        Some(
            div()
                .flex()
                .flex_col()
                .child(
                    div()
                        .id("upload-row")
                        .flex()
                        .gap(px(24.))
                        .pt(px(20.))
                        .pl(px(10.))
                        .pb(px(10.))
                        .pr(px(ROW_TAIL))
                        // The area is 14px narrower than the composer's outer box: 612 in a 626 box
                        // (`scrollableContainer_2x8-Qn` and `channelAttachmentArea_iH8bsl`, row-three-scroll).
                        .mr(px(12.))
                        .overflow_x_scroll()
                        .track_scroll(&handle)
                        .on_scroll({
                            let wheel_handle = handle.clone();
                            move |event: &gpui::ScrollEvent, _, cx| {
                                let max_x = f32::from(wheel_handle.max_offset().x);
                                if max_x <= 0.5 {
                                    return;
                                }
                                let delta = event.delta.pixel_delta(px(20.));
                                let dx = f32::from(delta.x);
                                let dy = f32::from(delta.y);
                                let move_x = if dx.abs() > 0.01 { dx } else { dy };
                                if move_x.abs() <= 0.01 {
                                    return;
                                }
                                let cur = wheel_handle.offset();
                                let next_x = (f32::from(cur.x) + move_x).clamp(-max_x, 0.);
                                wheel_handle.set_offset(point(px(next_x), cur.y));
                                cx.stop_propagation();
                            }
                        })
                        .children(cards),
                )
                .when(overflows, |this| {
                    this.child(upload_scrollbar(handle.clone()))
                })
                // The scrollbar takes room only when the row overflows: ask for another frame once that changes.
                .child(
                    canvas(
                        |_, _, _| {},
                        move |_, _, window, _| {
                            if (handle.max_offset().x > px(0.)) != overflows {
                                window.refresh();
                            }
                        },
                    )
                    .absolute()
                    .size_0(),
                )
                .into_any_element(),
        )
    }

    /// Renders `102077` (`j` in `ChannelAttachmentArea`) cards for active slash command
    /// `ATTACHMENT` (`11`) options: dashed `200x200` empty drop/click card (`emptyOption_GdswDh`,
    /// `optionName_GdswDh`, `IJyOUf` / `JJzx48`) or filled `"{option}: {filename}"` card.
    fn slash_attachment_option_cards(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some(pending) = self.slash.pending.as_ref() else {
            return Vec::new();
        };
        let opts = super::slash::active_options(&pending.cmd, &pending.filled);
        opts.iter()
            .filter(|opt| opt.kind == super::slash::ATTACHMENT)
            .enumerate()
            .map(|(idx, opt)| {
                let opt_name = opt.name.clone();
                let filled_name = pending
                    .filled
                    .iter()
                    .find(|f| f.opt.name == opt.name)
                    .map(|f| f.shown.clone());
                if let Some(filename) = filled_name {
                    div()
                        .id(format!("slash-attachment-filled-{idx}"))
                        .w(px(200.))
                        .h(px(200.))
                        .p(px(8.))
                        .rounded(px(8.))
                        .bg(color("--background-surface-high"))
                        .border_1()
                        .border_color(color("--border-normal"))
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .gap(px(8.))
                        .child(icon("cp_upload", 44., "--text-brand"))
                        .child(
                            div()
                                .w_full()
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(px(13.))
                                .line_height(px(18.))
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .child(
                                    div()
                                        .text_color(color("--text-default"))
                                        .child(format!("{opt_name}: ")),
                                )
                                .child(
                                    div()
                                        .font_weight(FontWeight(600.))
                                        .text_color(color("--text-brand"))
                                        .overflow_hidden()
                                        .text_ellipsis()
                                        .whitespace_nowrap()
                                        .child(filename),
                                ),
                        )
                        .into_any_element()
                } else {
                    div()
                        .id(format!("slash-attachment-empty-{idx}"))
                        .relative()
                        .w(px(200.))
                        .h(px(200.))
                        .p(px(8.))
                        .rounded(px(8.))
                        .bg(color("--background-surface-high"))
                        .border_2()
                        .border_dashed()
                        .border_color(color("--text-default"))
                        .hover(|s| s.border_color(color("--text-link")))
                        .cursor_pointer()
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.pick_files(cx);
                        }))
                        .child(
                            div()
                                .absolute()
                                .top(px(8.))
                                .right(px(8.))
                                .px(px(6.))
                                .py(px(2.))
                                .rounded(px(4.))
                                .bg(color("--background-base-lowest"))
                                .text_size(px(12.))
                                .line_height(px(16.))
                                .font_weight(FontWeight(500.))
                                .text_color(color("--text-default"))
                                .child(opt_name),
                        )
                        .child(
                            div()
                                .w(px(160.))
                                .flex()
                                .flex_col()
                                .items_center()
                                .gap(px(8.))
                                .child(icon("cp_upload", 56., "--text-muted"))
                                .child(
                                    div()
                                        .text_center()
                                        .text_size(px(13.))
                                        .line_height(px(18.))
                                        .text_color(color("--text-muted"))
                                        .child(slash_attachment_help_text(None)),
                                ),
                        )
                        .into_any_element()
                }
            })
            .collect()
    }
}

/// Help copy for an empty `102077` slash-command attachment option slot (`IJyOUf` / `JJzx48`).
pub(super) fn slash_attachment_help_text(types: Option<&str>) -> String {
    match types.filter(|s| !s.is_empty()) {
        Some(t) => dc_intl::format(
            "JJzx48",
            &[("types", dc_intl::Arg::Str(std::borrow::Cow::Borrowed(t)))],
        ),
        None => dc_intl::t("IJyOUf").to_owned(),
    }
}

/// Validates a file extension against an optional slash-command `fileTypes` allowlist (`102077` / `424170.M1`).
/// Returns `Err((title, body))` using `azO1Pe` / `5U9LSo` when rejected.
#[allow(dead_code)]
pub(super) fn validate_slash_attachment_ext(
    filename: &str,
    allowed_types: &[&str],
) -> Result<(), (String, String)> {
    if allowed_types.is_empty() {
        return Ok(());
    }
    let ext = filename
        .rsplit('.')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    let matches = allowed_types.iter().any(|t| match *t {
        "image" => matches!(
            ext.as_str(),
            "png" | "gif" | "jpg" | "jpeg" | "jfif" | "webp" | "avif"
        ),
        "video" => matches!(ext.as_str(), "mp4" | "mov" | "qt" | "webm"),
        "audio" => matches!(
            ext.as_str(),
            "mp3" | "m4a" | "wav" | "ogg" | "opus" | "flac"
        ),
        other => other.trim_start_matches('.').eq_ignore_ascii_case(&ext),
    });
    if matches {
        Ok(())
    } else {
        let joined = allowed_types.join(", ");
        Err((
            dc_intl::t("azO1Pe").to_owned(),
            dc_intl::format(
                "5U9LSo",
                &[(
                    "types",
                    dc_intl::Arg::Str(std::borrow::Cow::Borrowed(&joined)),
                )],
            ),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::{
        file_kind, slash_attachment_help_text, toggle_spoiler, validate_slash_attachment_ext,
    };

    #[test]
    fn slash_attachment_102077_help_and_validation() {
        assert_eq!(
            slash_attachment_help_text(None),
            "Drag and drop or click to upload file"
        );
        assert!(slash_attachment_help_text(Some("image")).contains("image"));
        assert!(validate_slash_attachment_ext("photo.png", &["image"]).is_ok());
        let err = validate_slash_attachment_ext("notes.txt", &["image"]).unwrap_err();
        assert_eq!(err.0, "Invalid file type");
        assert!(err.1.contains("image"));
        for k in [
            "IJyOUf", "JJzx48", "0r2WwT", "al+5qH", "Kzll3E", "azO1Pe", "5U9LSo",
        ] {
            assert!(dc_intl::has_key(k), "missing 102077 key {k}");
        }
    }

    #[test]
    fn the_spoiler_mark_switches_on_and_off() {
        assert_eq!(toggle_spoiler("cat.png"), "SPOILER_cat.png");
        assert_eq!(toggle_spoiler("SPOILER_cat.png"), "cat.png");
    }

    #[test]
    fn kinds_follow_the_official_table() {
        assert_eq!(file_kind("notes.txt", None), "document");
        assert_eq!(file_kind("main.rs.bak", None), "unknown");
        assert_eq!(file_kind("build.sh", None), "code");
        assert_eq!(file_kind("shot.png", Some("image/png")), "image");
        assert_eq!(file_kind("logo.svg", Some("image/svg+xml")), "webcode");
        assert_eq!(file_kind("pack.tar.gz", None), "archive");
        assert_eq!(file_kind("clip.aep", None), "ae");
    }
}

#[cfg(test)]
mod media_label_tests {
    /// Module 914905's accessible names of an upload card's picture.
    #[test]
    fn the_picture_is_named_by_its_file_and_alt_text() {
        assert_eq!(
            super::media_label("cat.png", None),
            "Open expanded image view for cat.png"
        );
        assert_eq!(
            super::media_label("", Some("")),
            "Open expanded image view for uploaded image"
        );
        assert!(super::media_label("cat.png", Some("a cat")).contains("a cat"));
    }
}
