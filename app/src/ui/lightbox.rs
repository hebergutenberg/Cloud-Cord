//! The media viewer (`MediaViewerModal`, module 2323): a picture from an attachment or an embed over a 0.92 black
//! scrim, with the sender and time at the top left, the zoom / forward / save / open pill and a close button at the top
//! right, and, with several pictures in the message, previous and next. Measured in
//! `design/dom/modals/lightbox-darker-cozy.json` and `lightbox-zoomed-darker-cozy.json`; the viewer carries
//! `theme-midnight` whatever the app's theme is.

use super::{Root, avatar_source, icon};
use dc_state::{Attachment, Message};
use dc_tokens::Theme;
use gpui::{
    AnyElement, ClipboardItem, Context, FontWeight, IntoElement, KeyDownEvent, MouseButton, Pixels,
    Point, SharedString, Window, deferred, div, img, prelude::*, px, rgba,
};

/// `ZOOM`: `setZoomed(true)` scales to this.
const ZOOM: f32 = 2.5;

/// Where the zoomed picture goes after a wheel turn: the zoomed viewer scrolls it as an overflowing box does, down
/// (positive `delta.1`) shows more of its bottom and right more of its right side, and it stops where its edge meets
/// the viewer's (an axis it does not overflow stays centred). `delta` is in pixels.
fn zoomed_wheel_offset(
    offset: (f32, f32),
    delta: (f32, f32),
    picture: (f32, f32),
    viewport: (f32, f32),
) -> (f32, f32) {
    let axis = |offset: f32, delta: f32, picture: f32, viewport: f32| {
        let reach = ((picture - viewport) / 2.).max(0.);
        (offset - delta).clamp(-reach, reach)
    };
    (
        axis(offset.0, delta.0, picture.0, viewport.0),
        axis(offset.1, delta.1, picture.1, viewport.1),
    )
}

fn midnight(name: &str) -> gpui::Rgba {
    rgba(Theme::Midnight.color(name))
}

/// One picture of the viewer.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Item {
    /// The key of the picture in `Root::images` (the one the message shows, until the full one arrives).
    pub key: String,
    /// The original file: what Open in Browser and Save use.
    pub url: String,
    /// The media proxy address the viewer fetches at its own size, with the query started.
    pub proxy: String,
    pub width: u32,
    pub height: u32,
    pub filename: String,
    pub animated: bool,
    pub is_video: bool,
    pub video_src: Option<String>,
    /// Silent looping video source for GIFV embeds (`embed.kind == "gifv"`), played via `inline_video`.
    pub gifv_src: Option<String>,
    /// Favorite GIF payload (module 439401 / 343552) for GIFV embeds and animated GIF images.
    pub favorite: Option<super::gifs::FavoriteTarget>,
    /// An attachment's own facts for View Details and Copy Attachment ID (module 2323: only for attachments).
    pub details: Option<Details>,
}

/// What View Details lists for an attachment (`media-viewer-details` of module 2323).
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Details {
    pub id: u64,
    /// Module 465856: the title with the file's extension when both are known, else the file name.
    pub name: String,
    /// `{width}x{height} ({size})`, the size in megabytes rounded up (module 255438 `Xq`).
    pub size: String,
    pub alt: Option<String>,
}

/// Module 465856 `A`.
fn display_name(title: Option<&str>, filename: &str) -> String {
    match title {
        Some(title) => {
            let extension = match filename.rfind('.') {
                Some(dot) if dot > 0 => &filename[dot..],
                _ => "",
            };
            format!("{title}{extension}")
        }
        None => filename.to_owned(),
    }
}

/// Module 255438 `Xq` of the size in kilobytes: whole megabytes rounded up below 1000, else gigabytes to a tenth.
fn size_label(bytes: u64) -> String {
    let megabytes = ((bytes as f64 / 1000.) / 1000.).ceil();
    if megabytes < 1000. {
        format!("{megabytes} MB")
    } else {
        let gigabytes = (megabytes / 1000. * 10.).round() / 10.;
        format!("{gigabytes} GB")
    }
}

/// The state of the open viewer.
pub(super) struct Lightbox {
    pub message: Message,
    pub items: Vec<Item>,
    pub index: usize,
    pub zoomed: bool,
    /// Where the zoomed picture is dragged to, from the middle.
    pub offset: Point<Pixels>,
    /// The pointer position and offset at the press of a drag.
    pub drag: Option<(Point<Pixels>, Point<Pixels>)>,
    pub saving: bool,
    /// The More menu (`image-menu` in module 2323) is open.
    pub more: bool,
    pub more_at: Option<Point<Pixels>>,
    /// The pointer is on View Details: its submenu is open.
    pub details_open: bool,
    /// Not in the pinned client: a picture a plugin opens without a message (Vencord's `openImageModal`), with no
    /// sender line and no Forward. Always false on the pinned client's paths.
    pub plain: bool,
}

/// The key a media thumbnail's bounds are recorded under, for the viewer's opening (`motion/media_open.rs`).
pub(super) fn source_key(item: &str) -> String {
    format!("lightbox-src:{item}")
}

/// Whether the viewer's item at `index` is a video.
fn items_video(root: &Root, index: usize) -> bool {
    root.lightbox
        .as_ref()
        .and_then(|open| open.items.get(index))
        .is_some_and(|item| item.is_video)
}

/// The message's pictures in the order the viewer pages through them: attachments, then embed pictures.
pub(super) fn items_of(message: &Message) -> Vec<Item> {
    let mut items: Vec<Item> = message
        .attachments
        .iter()
        .filter(|attachment| attachment.is_image() || attachment.is_video())
        .map(attachment_item)
        .collect();
    for (index, embed) in message.embeds.iter().enumerate() {
        for (key, image) in super::embed::viewer_pictures(message.id, index, embed) {
            let base = image.proxy_url.clone().unwrap_or_else(|| image.url.clone());
            let is_gifv = embed.kind == "gifv";
            let gifv_video = is_gifv.then_some(embed.video.as_ref()).flatten();
            let gifv_src = gifv_video
                .filter(|video| {
                    super::inline_video::supported_dimensions(video.width, video.height)
                })
                .map(|video| video.src().to_owned());
            let animated = is_gifv || image.is_animated();
            let favorite = if is_gifv {
                gifv_video.or(Some(&image)).map(|media| {
                    let src = media.src().to_owned();
                    let url = embed
                        .url
                        .as_deref()
                        .filter(|u| !u.is_empty())
                        .unwrap_or(&src)
                        .to_owned();
                    super::gifs::FavoriteTarget {
                        url,
                        src,
                        width: media.width.max(1),
                        height: media.height.max(1),
                        format: if gifv_video.is_some() { 2 } else { 1 },
                    }
                })
            } else if animated {
                let src = image.src().to_owned();
                let url = embed
                    .url
                    .as_deref()
                    .filter(|u| !u.is_empty())
                    .unwrap_or(&src)
                    .to_owned();
                Some(super::gifs::FavoriteTarget {
                    url,
                    src,
                    width: image.width.max(1),
                    height: image.height.max(1),
                    format: 1,
                })
            } else {
                None
            };
            let (width, height) = gifv_video
                .map(|video| (video.width.max(1), video.height.max(1)))
                .unwrap_or((image.width, image.height));
            items.push(Item {
                key,
                url: embed
                    .url
                    .clone()
                    .filter(|u| is_gifv && !u.is_empty())
                    .unwrap_or_else(|| image.url.clone()),
                proxy: format!("{base}{}", if base.contains('?') { "&" } else { "?" }),
                width,
                height,
                filename: filename_of(&image.url),
                animated,
                is_video: false,
                video_src: None,
                gifv_src,
                favorite,
                details: None,
            });
        }
        if embed.kind != "gifv"
            && let Some(video) = &embed.video
            && let Some(proxy) = &video.proxy_url
            && video.width <= 6016
            && video.height <= 3384
        {
            let name = filename_of(&video.url);
            items.push(Item {
                key: super::embed::image_key(message.id, index, "thumbnail"),
                url: video.url.clone(),
                proxy: proxy.clone(),
                width: video.width.max(1),
                height: video.height.max(1),
                filename: if name.is_empty() {
                    "video.mp4".to_owned()
                } else {
                    name
                },
                animated: false,
                is_video: true,
                video_src: Some(proxy.clone()),
                gifv_src: None,
                favorite: None,
                details: None,
            });
        }
    }
    for component in &message.extra.components {
        collect_component_items(message.id, component, &mut items);
    }
    items
}

fn component_media_item(key: String, media: &dc_state::components::Media) -> Item {
    let proxy = media.source().to_owned();
    let is_video = super::components::is_video_media(media);
    let url = if media.url.is_empty() {
        proxy.clone()
    } else {
        media.url.clone()
    };
    let name = filename_of(&url);
    let filename = if name.is_empty() || name == "image" {
        if is_video {
            "video.mp4".to_owned()
        } else {
            "image.png".to_owned()
        }
    } else {
        name
    };
    let animated = filename.to_ascii_lowercase().ends_with(".gif")
        || url.contains("animated=true")
        || proxy.contains("animated=true");
    Item {
        key,
        url,
        proxy,
        width: media.width.max(1),
        height: media.height.max(1),
        filename,
        animated,
        is_video,
        video_src: is_video.then(|| media.source().to_owned()),
        gifv_src: None,
        favorite: None,
        details: None,
    }
}

fn collect_component_items(
    message_id: dc_state::Id,
    component: &dc_state::components::Component,
    items: &mut Vec<Item>,
) {
    use dc_state::components::Component;
    match component {
        Component::ActionRow { components, .. } | Component::Container { components, .. } => {
            for inner in components {
                collect_component_items(message_id, inner, items);
            }
        }
        Component::Section {
            components,
            accessory,
            ..
        } => {
            for inner in components {
                collect_component_items(message_id, inner, items);
            }
            collect_component_items(message_id, accessory, items);
        }
        Component::Thumbnail { id, media, .. } => {
            items.push(component_media_item(
                super::components::media_key(message_id, id, 0),
                media,
            ));
        }
        Component::MediaGallery {
            id, items: gallery, ..
        } => {
            for (index, item) in gallery.iter().enumerate() {
                items.push(component_media_item(
                    super::components::media_key(message_id, id, index),
                    &item.media,
                ));
            }
        }
        _ => {}
    }
}

fn attachment_item(attachment: &Attachment) -> Item {
    let is_video = attachment.is_video();
    let video_src = is_video.then(|| {
        if attachment.proxy_url.is_empty() {
            attachment.url.clone()
        } else {
            attachment.proxy_url.clone()
        }
    });
    let animated = attachment.is_animated();
    let favorite = (!is_video && animated).then(|| {
        let src = if attachment.proxy_url.is_empty() {
            attachment.url.clone()
        } else {
            attachment.proxy_url.clone()
        };
        super::gifs::FavoriteTarget {
            url: attachment.url.clone(),
            src,
            width: attachment.width.unwrap_or(1).max(1),
            height: attachment.height.unwrap_or(1).max(1),
            format: 1,
        }
    });
    Item {
        key: format!("attachment:{}", attachment.id),
        url: attachment.url.clone(),
        proxy: attachment.proxy_url.clone(),
        width: attachment.width.unwrap_or(1),
        height: attachment.height.unwrap_or(1),
        filename: attachment.filename.clone(),
        animated,
        is_video,
        video_src,
        gifv_src: None,
        favorite,
        details: Some(Details {
            id: attachment.id,
            name: display_name(attachment.title.as_deref(), &attachment.filename),
            size: format!(
                "{}x{} ({})",
                attachment.width.unwrap_or(0),
                attachment.height.unwrap_or(0),
                size_label(attachment.size)
            ),
            // Not in the pinned client: BetterGifAltText (`plugin_hooks/better_gif_alt_text.rs`).
            alt: super::plugin_hooks::better_gif_alt_text(
                attachment.content_type.as_deref(),
                attachment
                    .description
                    .as_deref()
                    .filter(|alt| !alt.is_empty()),
                &attachment.url,
            )
            .map(std::borrow::Cow::into_owned),
        }),
    }
}

fn filename_of(url: &str) -> String {
    let path = url.split(['?', '#']).next().unwrap_or(url);
    let name = path.rsplit('/').next().unwrap_or("");
    if name.is_empty() {
        "image".to_owned()
    } else {
        name.to_owned()
    }
}

/// The index after stepping `delta` places in a list of `len`, wrapping at both ends as the carousel does.
pub(super) fn step(index: usize, len: usize, delta: i32) -> usize {
    if len == 0 {
        return 0;
    }
    (index as i64 + i64::from(delta)).rem_euclid(len as i64) as usize
}

/// `Uj` in module 515718: scaled down to the width, then to the height, never up.
pub(super) fn fit(width: u32, height: u32, max_width: i64, max_height: i64) -> (u32, u32) {
    let (mut w, mut h) = (f64::from(width), f64::from(height));
    if width as i64 != max_width || height as i64 != max_height {
        let by_width = if w > max_width as f64 {
            max_width as f64 / w
        } else {
            1.
        };
        w = (w * by_width).round().max(0.);
        h = (h * by_width).round().max(0.);
        let by_height = if h > max_height as f64 {
            max_height as f64 / h
        } else {
            1.
        };
        w = (w * by_height).round().max(0.);
        h = (h * by_height).round().max(0.);
    }
    (w as u32, h as u32)
}

/// Module 967758: the room a picture gets in a window of `viewport`, with or without the previous/next columns.
pub(super) fn stage(many: bool, width: u32, height: u32, viewport: (f32, f32)) -> (u32, u32) {
    let (vw, vh) = (viewport.0 as i64, viewport.1 as i64);
    let side = if many { 76 } else { 24 };
    let wide = fit(width, height, vw - side * 2, vh - 176);
    let tall = fit(width, height, vw - 544, vh - if many { 88 } else { 36 } * 2);
    if wide.0 >= tall.0 { wide } else { tall }
}

/// The viewer's timestamp: the time alone for today's message, `M/D/YYYY h:mm A` for an older one (both measured
/// in the lightbox goldens).
fn stamp(message: &Message) -> String {
    let local = message.local_time();
    let clock = super::settings::prefs::clock(&local);
    if local.date_naive() == chrono::Local::now().date_naive() {
        clock
    } else {
        format!("{} {clock}", local.format("%-m/%-d/%Y"))
    }
}

/// Target proxy resolution for the unzoomed lightbox stage, scaled by DPI and clamped to the
/// original asset dimensions and media proxy 4096 cap (module 515718 / 967758).
pub(super) fn stage_target_pixels(
    many: bool,
    width: u32,
    height: u32,
    viewport: (f32, f32),
    dpr: f32,
) -> (u32, u32) {
    let vp = if viewport.0 <= 0. || viewport.1 <= 0. {
        (1280., 720.)
    } else {
        viewport
    };
    let (w, h) = (width.max(1), height.max(1));
    let (sw, sh) = stage(many, w, h, vp);
    let ratio = dpr.clamp(1.0, 4.0);
    let tw = ((sw as f32 * ratio).round().max(1.) as u32)
        .min(w)
        .min(4096);
    let th = ((sh as f32 * ratio).round().max(1.) as u32)
        .min(h)
        .min(4096);
    (tw, th)
}

/// Module 541041 `H` + 248643: an attachment video's poster in the viewer is its proxy frame (`format=webp`) asked for
/// at the stage's size by the `LazyImage` around the player, not the message's thumbnail stretched.
fn video_poster_target(
    item: &Item,
    many: bool,
    viewport: (f32, f32),
    dpr: f32,
) -> Option<(String, String)> {
    if !item.key.starts_with("attachment:") {
        return None;
    }
    let (tw, th) = stage_target_pixels(many, item.width, item.height, viewport, dpr);
    Some((
        video_poster_key(&item.key),
        super::media_image::image_url(&item.proxy, false, tw, th),
    ))
}

fn video_poster_key(key: &str) -> String {
    format!("lightbox:stage:{key}")
}

fn lightbox_fetch_target(
    item: &Item,
    many: bool,
    zoomed: bool,
    plain: bool,
    viewport: (f32, f32),
    dpr: f32,
) -> Option<(String, String)> {
    if item.gifv_src.is_some() || item.proxy.is_empty() {
        return None;
    }
    if item.is_video {
        return video_poster_target(item, many, viewport, dpr);
    }
    let original_key = format!("lightbox:original:{}", item.key);
    if plain {
        return Some((original_key, item.proxy.clone()));
    }
    // Not in the pinned client: FixImagesQuality loads the original file (`plugin_hooks.rs`).
    if let Some(fixed) = super::plugin_hooks::fixed_image_url(
        &item.proxy,
        (item.width, item.height),
        item.animated,
        true,
    ) {
        return Some((original_key, fixed));
    }
    if zoomed {
        return Some((
            original_key,
            super::media_image::image_url(&item.proxy, item.animated, item.width, item.height),
        ));
    }
    let (tw, th) = stage_target_pixels(many, item.width, item.height, viewport, dpr);
    if tw >= item.width && th >= item.height {
        Some((
            original_key,
            super::media_image::image_url(&item.proxy, item.animated, item.width, item.height),
        ))
    } else {
        Some((
            format!("lightbox:stage:{}", item.key),
            super::media_image::image_url(&item.proxy, item.animated, tw, th),
        ))
    }
}

impl Root {
    /// A click on a picture of `message`: opens the viewer on the one with `key`.
    pub(super) fn open_lightbox(&mut self, message: &Message, key: &str, cx: &mut Context<Self>) {
        let items = items_of(message);
        let Some(index) = items.iter().position(|item| item.key == key) else {
            return;
        };
        if items[index].is_video {
            self.video_hub.borrow_mut().pause_all();
        }
        self.lightbox = Some(Lightbox {
            message: message.clone(),
            items,
            index,
            zoomed: false,
            offset: Point::default(),
            drag: None,
            saving: false,
            more: false,
            more_at: None,
            details_open: false,
            plain: false,
        });
        // Not in the pinned client: the viewer opens from the clicked thumbnail (`motion/media_open.rs`).
        let source = (!items_video(self, index))
            .then(|| {
                self.tip_anchors
                    .borrow()
                    .get(source_key(key).as_str())
                    .copied()
            })
            .flatten();
        super::motion::media_open::begin(key, source);
        self.lightbox_images();
        cx.notify();
    }

    /// Not in the pinned client: one picture shown from `url` (`width` by `height`) in the viewer with no message,
    /// `original` for Open in Browser and Save (`openImageModal` of Vencord's utilities, for BetterRoleContext and
    /// ViewIcons).
    pub(super) fn open_plain_picture(
        &mut self,
        url: String,
        original: String,
        (width, height): (u32, u32),
        cx: &mut Context<Self>,
    ) {
        let Some(message) = Message::from_value(&serde_json::json!({
            "id": "0", "channel_id": "0", "content": "", "timestamp": "1970-01-01T00:00:00+00:00",
            "author": {"id": "0", "username": ""},
        })) else {
            return;
        };
        let proxy = url.trim_end_matches(['?', '&']).to_owned();
        let filename = filename_of(&original);
        let animated =
            filename.to_ascii_lowercase().ends_with(".gif") || url.contains("animated=true");
        let favorite = animated.then(|| super::gifs::FavoriteTarget {
            url: original.clone(),
            src: url.clone(),
            width: width.max(1),
            height: height.max(1),
            format: 1,
        });
        self.lightbox = Some(Lightbox {
            message,
            items: vec![Item {
                key: format!("plain-picture:{url}"),
                animated,
                url: original,
                proxy,
                width,
                height,
                filename,
                is_video: false,
                video_src: None,
                gifv_src: None,
                favorite,
                details: None,
            }],
            index: 0,
            zoomed: false,
            offset: Point::default(),
            drag: None,
            saving: false,
            more: false,
            more_at: None,
            details_open: false,
            plain: true,
        });
        self.lightbox_images();
        cx.notify();
    }

    /// Module 914905 (`ChannelAttachmentUpload` with `shouldHideMediaOptions: true`): opens an
    /// already-decoded local pending upload preview in the plain media viewer without requiring
    /// a sent message or remote URL.
    pub(super) fn open_local_picture(
        &mut self,
        key: String,
        image: std::sync::Arc<gpui::Image>,
        filename: String,
        (width, height): (u32, u32),
        cx: &mut Context<Self>,
    ) {
        let Some(message) = Message::from_value(&serde_json::json!({
            "id": "0", "channel_id": "0", "content": "", "timestamp": "1970-01-01T00:00:00+00:00",
            "author": {"id": "0", "username": ""},
        })) else {
            return;
        };
        let cache_key = format!("upload-preview:{key}");
        self.images.insert(cache_key.clone(), image);
        self.lightbox = Some(Lightbox {
            message,
            items: vec![Item {
                key: cache_key,
                animated: false,
                url: String::new(),
                proxy: String::new(),
                width: width.max(1),
                height: height.max(1),
                filename,
                is_video: false,
                video_src: None,
                gifv_src: None,
                favorite: None,
                details: None,
            }],
            index: 0,
            zoomed: false,
            offset: Point::default(),
            drag: None,
            saving: false,
            more: false,
            more_at: None,
            details_open: false,
            plain: true,
        });
        cx.notify();
    }

    pub(super) fn close_lightbox(&mut self, cx: &mut Context<Self>) {
        self.image_zoom_clear();
        // Not in the pinned client: the picture runs back into its thumbnail first (`motion/media_open.rs`).
        let current = self
            .lightbox
            .as_ref()
            .filter(|open| !open.zoomed)
            .map(|open| open.items[open.index].key.clone());
        if let Some(item) = current {
            let now = self
                .tip_anchors
                .borrow()
                .get(source_key(&item).as_str())
                .copied();
            if super::motion::media_open::begin_close(&item, super::motion::reduced(), now) {
                cx.notify();
                return;
            }
        }
        self.close_lightbox_now(cx);
    }

    /// Closes the viewer at once.
    pub(super) fn close_lightbox_now(&mut self, cx: &mut Context<Self>) {
        self.image_zoom_clear();
        super::motion::media_open::end();
        self.lightbox = None;
        self.release_lightbox_videos(None, cx);
        cx.notify();
    }

    /// Warms up the viewer-sized (stage) asset on hover or press so clicking opens crisp immediately.
    pub(super) fn preload_lightbox_item(&mut self, message: &Message, key: &str) {
        let items = items_of(message);
        let many = items.len() > 1;
        let Some(item) = items.iter().find(|item| item.key == key) else {
            return;
        };
        if let Some((fetch_key, url)) = lightbox_fetch_target(
            item,
            many,
            false,
            false,
            self.viewport,
            super::media_image::pixel_ratio(),
        ) && fetch_key.starts_with("lightbox:stage:")
        {
            self.request_image(fetch_key, url);
        }
    }

    fn lightbox_request_original_current(&mut self) {
        let Some(open) = self.lightbox.as_ref() else {
            return;
        };
        if let Some((key, url)) = lightbox_fetch_target(
            &open.items[open.index],
            open.items.len() > 1,
            true,
            open.plain,
            self.viewport,
            super::media_image::pixel_ratio(),
        ) {
            self.request_image(key, url);
        }
    }

    /// The pictures next to the open one load at the viewer's size; the open one first.
    fn lightbox_images(&mut self) {
        let Some(open) = self.lightbox.as_ref() else {
            return;
        };
        let dpr = super::media_image::pixel_ratio();
        let wanted: Vec<(String, String)> = [0i32, 1, -1]
            .iter()
            .filter(|delta| {
                **delta == 0 || open.items.len() > 2 || (open.items.len() == 2 && **delta == 1)
            })
            .filter_map(|delta| {
                let item = &open.items[step(open.index, open.items.len(), *delta)];
                lightbox_fetch_target(
                    item,
                    open.items.len() > 1,
                    open.zoomed && *delta == 0,
                    open.plain,
                    self.viewport,
                    dpr,
                )
            })
            .collect();
        for (key, url) in wanted {
            self.request_image(key, url);
        }
    }

    pub(super) fn lightbox_step(&mut self, delta: i32, cx: &mut Context<Self>) {
        self.image_zoom_clear();
        self.video_hub.borrow_mut().pause_all();
        if let Some(open) = self.lightbox.as_mut() {
            open.index = step(open.index, open.items.len(), delta);
            open.zoomed = false;
            open.offset = Point::default();
            open.drag = None;
        }
        self.lightbox_images();
        cx.notify();
    }

    fn lightbox_zoom(&mut self, on: bool, cx: &mut Context<Self>) {
        if let Some(open) = self.lightbox.as_mut() {
            open.zoomed = on;
            open.offset = Point::default();
            open.drag = None;
        }
        if on {
            self.lightbox_images();
        }
        cx.notify();
    }

    /// The wheel over the zoomed viewer scrolls the picture (Shift+wheel sideways); unzoomed it does nothing.
    fn lightbox_wheel(&mut self, event: &gpui::ScrollEvent, cx: &mut Context<Self>) {
        let viewport = self.viewport;
        let Some(open) = self.lightbox.as_mut().filter(|open| open.zoomed) else {
            return;
        };
        let Some(item) = open.items.get(open.index).filter(|item| !item.is_video) else {
            return;
        };
        let (x, y) = match event.delta {
            gpui::ScrollDelta::Lines(lines) => (
                -lines.x * super::smooth_scroll::PIXELS_PER_LINE,
                -lines.y * super::smooth_scroll::PIXELS_PER_LINE,
            ),
            gpui::ScrollDelta::Pixels(pixels) => (-f32::from(pixels.x), -f32::from(pixels.y)),
        };
        let delta = if event.modifiers.shift && x == 0. {
            (y, 0.)
        } else {
            (x, y)
        };
        let (width, height) = stage(open.items.len() > 1, item.width, item.height, viewport);
        let picture = (width as f32 * ZOOM, height as f32 * ZOOM);
        let (offset_x, offset_y) = zoomed_wheel_offset(
            (f32::from(open.offset.x), f32::from(open.offset.y)),
            delta,
            picture,
            viewport,
        );
        let offset = Point::new(px(offset_x), px(offset_y));
        if offset != open.offset {
            open.offset = offset;
            cx.notify();
        }
        cx.stop_propagation();
    }

    /// Save Image (`saveImage` of module 253400) or Save Video: Save As named after the file.
    fn lightbox_save(&mut self, cx: &mut Context<Self>) {
        let Some(open) = self.lightbox.as_mut() else {
            return;
        };
        let item = open.items[open.index].clone();
        open.saving = true;
        let kind = if item.is_video {
            super::save_as::SaveKind::File
        } else {
            super::save_as::SaveKind::Image
        };
        self.save_as(item.url, &item.filename, kind, cx);
        cx.notify();
    }

    /// Escape closes, the arrows page. True when the key was the viewer's.
    pub(super) fn lightbox_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        // The Forward dialog stacked over the viewer takes the keys first.
        if self.lightbox.is_none() || self.forward.is_some() {
            return false;
        }
        match event.keystroke.key.as_str() {
            "escape" if self.lightbox.as_ref().is_some_and(|open| open.more) => {
                if let Some(open) = self.lightbox.as_mut() {
                    open.more = false;
                    open.more_at = None;
                }
                cx.notify();
            }
            "escape" => self.close_lightbox(cx),
            "left" => self.lightbox_step(-1, cx),
            "right" => self.lightbox_step(1, cx),
            _ => return false,
        }
        true
    }

    fn lightbox_button(
        &self,
        id: &'static str,
        name: &'static str,
        on: impl Fn(&mut Root, &mut Window, &mut Context<Root>) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .id(id)
            .size(px(32.))
            .flex_none()
            .rounded(px(8.))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .hover(|style| style.bg(midnight("--interactive-background-hover")))
            .child(icon(name, 16., "--icon-subtle").into_any_element())
            .on_click(cx.listener(move |this, _, window, cx| {
                on(this, window, cx);
                cx.stop_propagation();
            }))
            .into_any_element()
    }

    pub(super) fn lightbox_layer(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let open = self.lightbox.as_ref()?;
        let item = &open.items[open.index];
        let many = open.items.len() > 1;
        let (width, height) = stage(many, item.width, item.height, self.viewport);
        let scale = if open.zoomed { ZOOM } else { 1. };
        let picture = self
            .images
            .get(&format!("lightbox:original:{}", item.key))
            .or_else(|| self.images.get(&format!("lightbox:stage:{}", item.key)))
            .or_else(|| self.images.get(&item.key))
            .cloned();
        let picture_for_zoom = (!item.is_video).then(|| picture.clone()).flatten();
        let avatar = self
            .images
            .get(&avatar_source(&open.message.author).0)
            .cloned();
        let author_guild = self.guild_of_channel(open.message.channel_id);
        let panel = midnight("--background-surface-highest");
        let zoomed = open.zoomed;
        let (offset_x, offset_y) = (open.offset.x, open.offset.y);
        // Not in the pinned client: the shared transition from the thumbnail (`motion/media_open.rs`): the picture's
        // offset and scale, and the scrim's share of its darkness. A closing that has run back ends the viewer.
        let shared = (!zoomed && !item.is_video)
            .then(|| super::motion::media_open::frame(&item.key))
            .flatten();
        if let Some((t, _, true)) = shared
            && t <= 0.
        {
            let root = cx.entity();
            cx.defer(move |cx| root.update(cx, |this, cx| this.close_lightbox_now(cx)));
        }
        let (shared_offset, shared_scale) = shared.map_or(((0., 0.), 1.), |(t, source, _)| {
            super::motion::media_open::pose(
                t,
                source,
                (self.viewport.0 / 2., self.viewport.1 / 2.),
                (width as f32 * scale, height as f32 * scale),
            )
        });

        let bar = div()
            .absolute()
            .top(px(36.))
            .left(px(24.))
            .h(px(40.))
            .flex()
            .items_center()
            .gap(px(12.))
            .child(
                div()
                    .size(px(40.))
                    .flex_none()
                    .rounded_full()
                    .overflow_hidden()
                    .children(avatar.map(|picture| img(picture).size(px(40.)).rounded_full())),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .h(px(22.))
                            .text_size(px(16.))
                            .line_height(px(22.))
                            .font_weight(FontWeight(500.))
                            // `eu.A` of module 2323 (module 943220, over the username of module 315934) is the
                            // message's own author name: the member's name in the server, in their role colour.
                            .text_color(self.guild_author_color_for(
                                author_guild,
                                open.message.author.id,
                                "--text-strong",
                            ))
                            .child(self.guild_display_name_in(author_guild, &open.message.author)),
                    )
                    .child(
                        div()
                            .h(px(16.))
                            .text_size(px(12.))
                            .line_height(px(16.))
                            .font_weight(FontWeight(500.))
                            .text_color(midnight("--text-muted"))
                            .child(stamp(&open.message)),
                    ),
            );

        let forward_message = open.message.clone();
        let open_url = item.url.clone();
        let favorite_target = item.favorite.clone().or_else(|| {
            (!item.is_video
                && picture
                    .as_ref()
                    .is_some_and(|pic| super::gif_tiles::animated(pic.bytes())))
            .then(|| super::gifs::FavoriteTarget {
                url: item.url.clone(),
                src: item.proxy.trim_end_matches(['?', '&']).to_owned(),
                width: item.width.max(1),
                height: item.height.max(1),
                format: 1,
            })
        });
        let pill = div()
            .absolute()
            .top(px(36.))
            .right(px(76.))
            .h(px(40.))
            .p(px(3.))
            .gap(px(4.))
            .flex()
            .items_center()
            .rounded(px(12.))
            .border_1()
            .border_color(midnight("--border-subtle"))
            .bg(panel)
            .children(favorite_target.map(|target| {
                let favored = self.is_favorite_gif(&target.url);
                let tip_text = if favored {
                    dc_intl::t!("5/NS74")
                } else {
                    dc_intl::t!("nIH0v8")
                };
                self.with_tip(
                    "lightbox-favorite-tip",
                    super::tooltip::Tip::text(tip_text, super::tooltip::Side::Bottom),
                    div()
                        .id("lightbox-favorite")
                        .size(px(32.))
                        .rounded(px(8.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .hover(|style| style.bg(midnight("--background-mod-subtle")))
                        .child(icon(
                            if favored {
                                "gif_favorite_filled"
                            } else {
                                "gif_favorite"
                            },
                            20.,
                            if favored {
                                "--yellow-300"
                            } else {
                                "--icon-default"
                            },
                        ))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.toggle_favorite_gif_target(&target, cx);
                            cx.stop_propagation();
                        })),
                    cx,
                )
            }))
            // Module 2323 `eW`: every pill button names itself in a tooltip below it ("Zoom In" / "Zoom Out",
            // "Forward", "Save Image" / "Save Video", "Open in Browser", "More").
            .children((!item.is_video).then(|| {
                self.with_tip(
                    "lightbox-zoom-tip",
                    super::tooltip::Tip::text(
                        dc_intl::t(if zoomed { "vOFof8" } else { "Kt4gZ6" }),
                        super::tooltip::Side::Bottom,
                    ),
                    self.lightbox_button(
                        "lightbox-zoom",
                        if zoomed { "lb_zoom_out" } else { "lb_zoom_in" },
                        move |this, _, cx| this.lightbox_zoom(!zoomed, cx),
                        cx,
                    ),
                    cx,
                )
            }))
            .children((!open.plain).then(|| {
                self.with_tip(
                    "lightbox-forward-tip",
                    super::tooltip::Tip::text(dc_intl::t("I3ltXO"), super::tooltip::Side::Bottom),
                    self.lightbox_button(
                        "lightbox-forward",
                        "lb_forward",
                        move |this, window, cx| {
                            this.open_forward(forward_message.clone(), window, cx);
                        },
                        cx,
                    ),
                    cx,
                )
            }))
            .child(self.with_tip(
                "lightbox-save-tip",
                super::tooltip::Tip::text(
                    dc_intl::t(if item.is_video { "JVuuz3" } else { "S/xNKV" }),
                    super::tooltip::Side::Bottom,
                ),
                self.lightbox_button(
                    "lightbox-save",
                    "lb_download",
                    |this, _, cx| this.lightbox_save(cx),
                    cx,
                ),
                cx,
            ))
            .children((!item.is_video && super::plugin_hooks::remix_revived::on()).then(|| {
                let remix_url = item.url.clone();
                self.with_tip(
                    "lightbox-remix-tip",
                    super::tooltip::Tip::text("Remix Image", super::tooltip::Side::Bottom),
                    self.lightbox_button(
                        "lightbox-remix",
                        "clips_pencil",
                        move |this, _, cx| {
                            let url = remix_url.clone();
                            this.close_lightbox(cx);
                            this.open_remix_from_url(url, cx);
                        },
                        cx,
                    ),
                    cx,
                )
            }))
            .child(self.with_tip(
                "lightbox-open-tip",
                super::tooltip::Tip::text(dc_intl::t("q5jLJB"), super::tooltip::Side::Bottom),
                self.lightbox_button(
                    "lightbox-open",
                    "lb_open",
                    move |_, _, cx| cx.open_url(&open_url),
                    cx,
                ),
                cx,
            ))
            .child(self.with_tip(
                "lightbox-more-tip",
                super::tooltip::Tip::text(dc_intl::t("UKOtz+"), super::tooltip::Side::Bottom),
                self.lightbox_button(
                    "lightbox-more",
                    "lb_more",
                    |this, _, cx| {
                        if let Some(open) = this.lightbox.as_mut() {
                            open.more = !open.more;
                            open.more_at = None;
                        }
                        cx.notify();
                    },
                    cx,
                ),
                cx,
            ));

        let close = div()
            .id("lightbox-close")
            .absolute()
            .top(px(36.))
            .right(px(24.))
            .size(px(40.))
            .rounded(px(12.))
            .bg(panel)
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .child(icon("lb_close", 20., "--icon-default"))
            .on_click(cx.listener(|this, _, _, cx| {
                this.close_lightbox(cx);
                cx.stop_propagation();
            }));

        let stage = if item.is_video {
            let player = self.render_media_player(
                super::video_player::PlayerSpec {
                    key: format!("lb:{}", item.key),
                    src: item.video_src.clone().unwrap_or_else(|| item.proxy.clone()),
                    width: (width as f32).max(150.0),
                    height: (height as f32).max(110.0),
                    aspect_size: (item.width.max(1), item.height.max(1)),
                    radius: 0.0,
                    // The stage-sized poster once it is in; the message's thumbnail until then.
                    poster_key: Some(
                        Some(video_poster_key(&item.key))
                            .filter(|key| self.images.get(key).is_some())
                            .unwrap_or_else(|| item.key.clone()),
                    ),
                    auto_play: true,
                    allow_fullscreen: true,
                    is_fullscreen_view: false,
                    actions: None,
                },
                cx,
            );
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .overflow_hidden()
                .child(
                    div()
                        .id("lightbox-video-stage")
                        .on_click(|_, _, cx| cx.stop_propagation())
                        // Module 2323: right-clicking lightbox media opens `image-context` (`177079`), not the `...` menu.
                        .on_mouse_up(
                            MouseButton::Right,
                            cx.listener(|this, event: &gpui::MouseUpEvent, _, cx| {
                                if let Some(item) = this
                                    .lightbox
                                    .as_ref()
                                    .and_then(|open| open.items.get(open.index))
                                    .cloned()
                                {
                                    if let Some(open) = this.lightbox.as_mut() {
                                        open.more = false;
                                        open.details_open = false;
                                    }
                                    this.context.image_target = Some((item.url, Some(item.key)));
                                    this.open_context_menu(
                                        super::context_menu::Target::Image,
                                        event.position,
                                        cx,
                                    );
                                }
                                cx.stop_propagation();
                            }),
                        )
                        .child(player),
                )
        } else {
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .overflow_hidden()
                .child(
                    div()
                        .id("lightbox-picture")
                        .w(px(width as f32 * scale))
                        .h(px(height as f32 * scale))
                        .flex_none()
                        .relative()
                        .left(offset_x + px(shared_offset.0))
                        .top(offset_y + px(shared_offset.1))
                        .when(shared_scale != 1., |this| {
                            this.paint_scale(shared_scale, gpui::point(0.5, 0.5))
                        })
                        .cursor_pointer()
                        .on_mouse_up(
                            MouseButton::Right,
                            cx.listener(|this, event: &gpui::MouseUpEvent, _, cx| {
                                if let Some(item) = this
                                    .lightbox
                                    .as_ref()
                                    .and_then(|open| open.items.get(open.index))
                                    .cloned()
                                {
                                    if let Some(open) = this.lightbox.as_mut() {
                                        open.more = false;
                                        open.details_open = false;
                                    }
                                    this.context.image_target = Some((item.url, Some(item.key)));
                                    this.open_context_menu(
                                        super::context_menu::Target::Image,
                                        event.position,
                                        cx,
                                    );
                                }
                                cx.stop_propagation();
                            }),
                        )
                        // An animation plays in its own decoded tile (`gif_tiles`) or looping video (`inline_video`
                        // for GIFV embeds): the media viewer always plays it instead of freezing on a static frame.
                        .children(picture.map(|picture| {
                            if item.gifv_src.is_none()
                                && super::gif_tiles::animated(picture.bytes())
                            {
                                let ratio = self.ui_scale.get().max(1.);
                                self.media_tile(
                                    &format!("lightbox-{}", item.key),
                                    picture,
                                    super::gif_tiles::TileLook {
                                        // Zoom changes the decoded resolution once; panning keeps it unchanged.
                                        pixels: (
                                            ((width as f32 * ratio * scale).round().max(1.) as u32)
                                                .min(item.width),
                                            ((height as f32 * ratio * scale).round().max(1.)
                                                as u32)
                                                .min(item.height),
                                        ),
                                        radius: 0.,
                                        cover: false,
                                        post: None,
                                        wanted: true,
                                    },
                                    cx,
                                )
                            } else {
                                img(picture)
                                    .id(SharedString::from(format!("lightbox-image-{}", item.key)))
                                    .w(px(width as f32 * scale))
                                    .h(px(height as f32 * scale))
                                    .into_any_element()
                            }
                        }))
                        .children(item.gifv_src.as_deref().map(|src| {
                            let ratio = self.ui_scale.get().max(1.);
                            let decode_w = ((width as f32 * ratio).round().max(1.) as u32)
                                .min(item.width.max(1));
                            let decode_h = ((height as f32 * ratio).round().max(1.) as u32)
                                .min(item.height.max(1));
                            self.lightbox_inline_video(&item.key, src, (decode_w, decode_h), cx)
                        }))
                        // Not in the pinned client: ImageZoom bounds probe (`plugin_hooks/image_zoom.rs`).
                        .children(self.image_zoom_probe())
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, event: &gpui::MouseDownEvent, _, cx| {
                                // Not in the pinned client: ImageZoom's lens takes the press.
                                if this.image_zoom_press(event.position, cx) {
                                    this.lightbox_request_original_current();
                                    cx.stop_propagation();
                                    return;
                                }
                                if let Some(open) = this.lightbox.as_mut() {
                                    if open.more {
                                        open.more = false;
                                        open.more_at = None;
                                        open.drag = None;
                                        cx.stop_propagation();
                                        cx.notify();
                                        return;
                                    }
                                    open.drag = Some((event.position, open.offset));
                                }
                                cx.stop_propagation();
                            }),
                        )
                        .on_mouse_move(cx.listener(|this, event: &gpui::MouseMoveEvent, _, cx| {
                            // Not in the pinned client: ImageZoom's lens follows the pointer.
                            if this.image_zoom_move(
                                event.position,
                                event.pressed_button == Some(MouseButton::Left),
                                cx,
                            ) {
                                cx.stop_propagation();
                                return;
                            }
                            if let Some(open) = this.lightbox.as_mut()
                                && open.zoomed
                                && let Some((from, start)) = open.drag
                            {
                                open.offset = start + (event.position - from);
                                cx.notify();
                            }
                        }))
                        // Not in the pinned client: ImageZoom's wheel while the lens is held.
                        .on_scroll(cx.listener(|this, event: &gpui::ScrollEvent, _, cx| {
                            let delta = match event.delta {
                                gpui::ScrollDelta::Lines(lines) => -lines.y * 100.,
                                gpui::ScrollDelta::Pixels(pixels) => -f32::from(pixels.y),
                            };
                            if this.image_zoom_scroll(delta, event.modifiers.shift, cx) {
                                cx.stop_propagation();
                            }
                        }))
                        .on_mouse_up(
                            MouseButton::Left,
                            cx.listener(|this, event: &gpui::MouseUpEvent, _, cx| {
                                // Not in the pinned client: ImageZoom's lens ends, the viewer keeps its zoom.
                                if this.image_zoom_release(cx) {
                                    cx.stop_propagation();
                                    return;
                                }
                                if this
                                    .lightbox
                                    .as_ref()
                                    .is_none_or(|open| open.drag.is_none())
                                {
                                    cx.stop_propagation();
                                    return;
                                }
                                // A press that moved is a drag; one that did not toggles the zoom.
                                let moved = this.lightbox.as_ref().is_some_and(|open| {
                                    open.drag.is_some_and(|(from, _)| {
                                        let delta = event.position - from;
                                        f32::from(delta.x).abs() > 3.
                                            || f32::from(delta.y).abs() > 3.
                                    })
                                });
                                if let Some(open) = this.lightbox.as_mut() {
                                    open.drag = None;
                                }
                                if !moved {
                                    let on =
                                        this.lightbox.as_ref().is_some_and(|open| !open.zoomed);
                                    this.lightbox_zoom(on, cx);
                                }
                                cx.stop_propagation();
                            }),
                        ),
                )
        };

        let arrows = (many && !zoomed).then(|| {
            div()
                .absolute()
                .inset_0()
                .child(self.lightbox_arrow("lightbox-previous", -1, cx))
                .child(self.lightbox_arrow("lightbox-next", 1, cx))
        });

        // The media viewer is a modal (module 256905, `backdropStyle: LIGHTBOX`): the scrim fades in on the modal
        // spring (module 462824), and the viewer is on the legacy root (`EO` in module 935462 with `animation:
        // SUBTLE`, module 2323): it fades over 200 ms `Easing.out(quad)` without the scale.
        let pose = super::motion::legacy_modal_pose("lightbox", "lightbox", true);
        let layer = div()
            .id("lightbox")
            .absolute()
            .inset_0()
            .bg(match shared {
                Some((t, _, _)) => gpui::Rgba {
                    a: (0xeb as f32 / 255.) * t.clamp(0., 1.),
                    ..gpui::rgba(0x000000eb)
                },
                None => pose.dim(gpui::rgba(0x000000eb)),
            })
            .occlude()
            .on_click(cx.listener(|this, _, _, cx| {
                if let Some(open) = this.lightbox.as_mut().filter(|open| open.more) {
                    open.more = false;
                    open.more_at = None;
                    cx.notify();
                } else {
                    this.close_lightbox(cx);
                }
            }))
            .on_mouse_move(cx.listener(|this, event: &gpui::MouseMoveEvent, _, cx| {
                if this.image_zoom_move(
                    event.position,
                    event.pressed_button == Some(MouseButton::Left),
                    cx,
                ) {
                    cx.stop_propagation();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.image_zoom_release(cx) {
                        cx.stop_propagation();
                    }
                }),
            )
            .on_scroll(cx.listener(|this, event: &gpui::ScrollEvent, _, cx| {
                let delta = match event.delta {
                    gpui::ScrollDelta::Lines(lines) => -lines.y * 100.,
                    gpui::ScrollDelta::Pixels(pixels) => -f32::from(pixels.y),
                };
                if this.image_zoom_scroll(delta, event.modifiers.shift, cx) {
                    cx.stop_propagation();
                    return;
                }
                this.lightbox_wheel(event, cx);
            }))
            .child({
                // Not in the pinned client: with the shared transition the picture is not faded, and the controls
                // fade in and out with the transition (`motion/media_open.rs`).
                let (content, controls) = match shared {
                    Some((t, _, _)) => (1., t.clamp(0., 1.)),
                    None => (pose.opacity, 1.),
                };
                div()
                    .absolute()
                    .inset_0()
                    .when(content < 1., |this| this.opacity(content))
                    .child(stage)
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .when(controls < 1., |this| this.opacity(controls))
                            .children(arrows)
                            .children((many && !zoomed).then(|| self.lightbox_gallery(cx)))
                            // The sender and the pill fade while zoomed; the close button stays.
                            .children((!zoomed && !open.plain).then_some(bar))
                            .children((!zoomed).then_some(pill))
                            .children(open.more.then(|| self.lightbox_more_menu(cx)))
                            .child(close),
                    )
            })
            .children(picture_for_zoom.and_then(|picture| self.image_zoom_overlay(picture)));
        Some(deferred(layer).with_priority(2).into_any_element())
    }

    /// The menu under More: Copy Image and Copy Media Link, as module 2323's `image-menu` lists them.
    fn lightbox_more_menu(&self, cx: &mut Context<Self>) -> AnyElement {
        let current = self
            .lightbox
            .as_ref()
            .and_then(|open| open.items.get(open.index));
        let is_video = current.is_some_and(|item| item.is_video);
        let can_copy =
            current.is_some_and(|item| !item.is_video && super::menu::can_copy_image(&item.url));
        // Menu items of module 165862 (`data-menu-migrated: true`): 8px padding, 36px with 20px LEADING icon.
        let row = |id: &'static str, label: &'static str, cx: &mut Context<Self>| {
            let glyph = if id == "lightbox-copy-image" {
                "menu_copy_text"
            } else {
                "menu_copy_message_link"
            };
            div()
                .id(id)
                .h(px(36.))
                .px(px(8.))
                .rounded(px(4.))
                .flex()
                .items_center()
                .gap(px(8.))
                .cursor_pointer()
                .hover(|this| this.bg(midnight("--interactive-background-hover")))
                .text_size(px(14.))
                .line_height(px(18.))
                .font_weight(FontWeight(500.))
                .text_color(midnight("--text-strong"))
                .child(icon(glyph, 20., "--interactive-text-default"))
                .child(label)
                .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                    if *hovered && let Some(open) = this.lightbox.as_mut() {
                        open.details_open = false;
                        cx.notify();
                    }
                }))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.lightbox_copy(id == "lightbox-copy-image", cx)
                }))
        };
        let at = self
            .lightbox
            .as_ref()
            .and_then(|open| open.more_at)
            .unwrap_or_else(|| gpui::point(px((self.viewport.0 - 276.).max(8.)), px(84.)));
        let item = self
            .lightbox
            .as_ref()
            .map(|open| open.items[open.index].clone());
        let details = item.as_ref().and_then(|item| item.details.clone());
        let details_open = self.lightbox.as_ref().is_some_and(|open| open.details_open);
        let developer = self.developer_mode();
        // `separator_M3qk4j`: 8px above and below, the scroller's full width.
        let separator = || div().my(px(8.)).h(px(1.)).bg(midnight("--border-subtle"));
        // `eB` of module 2323: a row with its value under the label; a click copies the value.
        let detail_row =
            |id: &'static str, label: &'static str, value: String, cx: &mut Context<Self>| {
                let copied = value.clone();
                div()
                    .id(id)
                    .py(px(8.))
                    .px(px(8.))
                    .rounded(px(4.))
                    .flex()
                    .flex_col()
                    .cursor_pointer()
                    .hover(|this| this.bg(midnight("--background-mod-subtle")))
                    .child(
                        div()
                            .text_size(px(14.))
                            .line_height(px(18.))
                            .font_weight(FontWeight(500.))
                            .text_color(midnight("--text-default"))
                            .child(label),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .line_height(px(16.))
                            .text_color(midnight("--text-muted"))
                            .overflow_hidden()
                            .text_ellipsis()
                            .whitespace_nowrap()
                            .child(value),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()));
                        this.show_success_toast("Copied to clipboard.".to_owned(), cx);
                        if let Some(open) = this.lightbox.as_mut() {
                            open.more = false;
                            open.details_open = false;
                        }
                        cx.notify();
                    }))
            };
        let submenu = details.as_ref().filter(|_| details_open).map(|details| {
            div()
                .id("lightbox-details-menu")
                .occlude()
                .absolute()
                .child(self.anchor_probe("lightbox-details-menu"))
                // `submenu_M3qk4j`: beside the menu, at least 188 and at most 320 wide.
                .left_full()
                .ml(px(-4.))
                .top(px(if !can_copy { 53. } else { 89. }))
                .min_w(px(188.))
                .max_w(px(320.))
                .p(px(8.))
                .rounded(px(8.))
                .border_1()
                .border_color(midnight("--border-subtle"))
                .bg(midnight("--background-surface-highest"))
                .flex()
                .flex_col()
                .child(detail_row(
                    "lightbox-details-name",
                    "Filename",
                    details.name.clone(),
                    cx,
                ))
                .child(detail_row(
                    "lightbox-details-size",
                    "Size",
                    details.size.clone(),
                    cx,
                ))
                .children(details.alt.clone().map(|alt| {
                    detail_row("lightbox-details-alt", "Description (Alt Text)", alt, cx)
                }))
                .on_click(|_, _, cx| cx.stop_propagation())
        });
        let view_details = details.as_ref().map(|_| {
            div()
                .id("lightbox-view-details")
                .h(px(36.))
                .px(px(8.))
                .rounded(px(4.))
                .flex()
                .items_center()
                .justify_between()
                .cursor_pointer()
                .when(details_open, |this| {
                    this.bg(midnight("--background-mod-subtle"))
                })
                .hover(|this| this.bg(midnight("--background-mod-subtle")))
                .text_size(px(14.))
                .line_height(px(18.))
                .font_weight(FontWeight(500.))
                .text_color(midnight("--text-default"))
                .child("View Details")
                .child(
                    gpui::svg()
                        .path("icons/menu_caret.svg")
                        .size(px(20.))
                        .flex_none()
                        .text_color(midnight("--text-muted")),
                )
                .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                    if *hovered && let Some(open) = this.lightbox.as_mut() {
                        open.details_open = true;
                        cx.notify();
                    }
                }))
        });
        let copy_id = details.as_ref().filter(|_| developer).map(|details| {
            let id = details.id.to_string();
            div()
                .id("lightbox-copy-attachment-id")
                .h(px(36.))
                .px(px(8.))
                .rounded(px(4.))
                .flex()
                .items_center()
                .gap(px(8.))
                .cursor_pointer()
                .hover(|this| this.bg(midnight("--interactive-background-hover")))
                .text_size(px(14.))
                .line_height(px(18.))
                .font_weight(FontWeight(500.))
                .text_color(midnight("--text-strong"))
                .child(icon("menu_id", 20., "--interactive-text-default"))
                .child("Copy Attachment ID")
                .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                    if *hovered && let Some(open) = this.lightbox.as_mut() {
                        open.details_open = false;
                        cx.notify();
                    }
                }))
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(id.clone()));
                    if let Some(open) = this.lightbox.as_mut() {
                        open.more = false;
                    }
                    cx.notify();
                }))
        });
        let _ = is_video;
        // `image-menu` of module 2323: the copy group, View Details (attachments), Copy Attachment ID (Developer
        // Mode).
        let menu = div()
            .id("lightbox-more-menu")
            .occlude()
            .relative()
            // `flexible_M3qk4j`: as wide as its rows, 144 to 320.
            .min_w(px(144.))
            .max_w(px(320.))
            .p(px(8.))
            .rounded(px(8.))
            .border_1()
            .border_color(midnight("--border-subtle"))
            .bg(midnight("--background-surface-higher"))
            .shadow(vec![super::shadow_high()])
            .flex()
            .flex_col()
            .on_mouse_down_out(cx.listener(|this, event: &gpui::MouseDownEvent, _, cx| {
                let in_details = this
                    .tip_anchors
                    .borrow()
                    .get("lightbox-details-menu")
                    .is_some_and(|b| b.contains(&event.position));
                if !in_details && let Some(open) = this.lightbox.as_mut() {
                    open.more = false;
                    open.details_open = false;
                    open.more_at = None;
                    if event.button != MouseButton::Right {
                        cx.stop_propagation();
                    }
                    cx.notify();
                }
            }))
            .children(can_copy.then(|| row("lightbox-copy-image", "Copy Image", cx)))
            .child(row("lightbox-copy-link", "Copy Media Link", cx))
            .when(view_details.is_some() || copy_id.is_some(), |this| {
                this.child(separator())
            })
            .children(view_details)
            .children(copy_id)
            .children(submenu)
            .on_click(|_, _, cx| cx.stop_propagation());
        deferred(
            gpui::anchored()
                .position(at)
                .snap_to_window_with_margin(px(8.))
                .child(menu),
        )
        .with_priority(3)
        .into_any_element()
    }

    /// Copy Image puts the picture on the clipboard; Copy Media Link, its address.
    fn lightbox_copy(&mut self, image: bool, cx: &mut Context<Self>) {
        let Some(open) = self.lightbox.as_mut() else {
            return;
        };
        open.more = false;
        let item = open.items[open.index].clone();
        if image {
            let candidates = [
                format!("lightbox:original:{}", item.key),
                format!("lightbox:stage:{}", item.key),
                item.key.clone(),
            ];
            let found = candidates
                .iter()
                .find_map(|key| {
                    self.images
                        .get(key)
                        .filter(|pic| !pic.bytes().is_empty())
                        .map(|pic| (key.clone(), pic.clone()))
                })
                .or_else(|| {
                    candidates
                        .iter()
                        .find_map(|key| self.images.get(key).map(|pic| (key.clone(), pic.clone())))
                });
            match found {
                Some((key, picture)) => {
                    self.copy_picture_with_source(Some(key), Some(item.url), picture, cx);
                }
                None => self.put_app_toast("Unable to copy image".to_owned(), false, cx),
            }
        } else {
            cx.write_to_clipboard(ClipboardItem::new_string(item.url));
            self.show_success_toast("Link Copied!".to_owned(), cx);
        }
        cx.notify();
    }

    /// `navPrev_ELGJ1P` / `navNext_ELGJ1P`: 40px buttons 24px from the window's sides, centered on its height.
    fn lightbox_arrow(&self, id: &'static str, delta: i32, cx: &mut Context<Self>) -> AnyElement {
        let base = div()
            .id(id)
            .absolute()
            .top(px(self.viewport.1 / 2. - 20.))
            .size(px(40.))
            .rounded(px(12.))
            .bg(midnight("--background-surface-highest"))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .child(icon(
                if delta < 0 {
                    "lb_arrow_left"
                } else {
                    "lb_arrow_right"
                },
                20.,
                "--icon-default",
            ))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.lightbox_step(delta, cx);
                cx.stop_propagation();
            }));
        if delta < 0 {
            base.left(px(24.))
        } else {
            base.right(px(24.))
        }
        .into_any_element()
    }

    /// `galleryContainer_wS56g1`: 40px thumbnails 2px apart, 24px above the window's bottom, the current one lit and
    /// the rest at half brightness; the ends are rounded 8px and the others 2px.
    fn lightbox_gallery(&self, cx: &mut Context<Self>) -> AnyElement {
        let open = self.lightbox.as_ref().expect("the viewer is open");
        let count = open.items.len();
        let thumbs = open.items.iter().enumerate().map(|(index, item)| {
            let picture = self
                .images
                .get(&item.key)
                .or_else(|| self.images.get(&format!("lightbox:{}", item.key)))
                .cloned();
            let (left, right) = (
                if index == 0 { 8. } else { 2. },
                if index + 1 == count { 8. } else { 2. },
            );
            div()
                .id(SharedString::from(format!("lightbox-thumb-{index}")))
                .size(px(40.))
                .flex_none()
                .overflow_hidden()
                .bg(gpui::rgb(0x000000))
                .rounded_tl(px(left))
                .rounded_bl(px(left))
                .rounded_tr(px(right))
                .rounded_br(px(right))
                .cursor_pointer()
                .when(index != open.index, |this| this.opacity(0.5))
                .children(
                    picture
                        .map(|picture| img(picture).size_full().object_fit(gpui::ObjectFit::Cover)),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    let current = this.lightbox.as_ref().map_or(0, |open| open.index);
                    this.lightbox_step(index as i32 - current as i32, cx);
                    cx.stop_propagation();
                }))
        });
        div()
            .absolute()
            .bottom(px(24.))
            .left_0()
            .right_0()
            .h(px(56.))
            .flex()
            .justify_center()
            .child(
                div()
                    .h(px(56.))
                    .pl(px(8.))
                    .pr(px(10.))
                    .pt(px(4.))
                    .flex()
                    .gap(px(2.))
                    .children(thumbs),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod details_tests {
    use super::{display_name, size_label};

    /// Modules 465856 and 255438 as View Details uses them.
    #[test]
    fn details_name_and_size_follow_the_pinned_helpers() {
        assert_eq!(display_name(Some("Holiday"), "IMG_0001.png"), "Holiday.png");
        assert_eq!(display_name(Some("Notes"), "notes"), "Notes");
        assert_eq!(display_name(None, "clip.mp4"), "clip.mp4");
        assert_eq!(size_label(32_746), "1 MB");
        assert_eq!(size_label(1_000_000), "1 MB");
        assert_eq!(size_label(1_000_001), "2 MB");
        assert_eq!(size_label(1_234_000_000), "1.2 GB");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_wheel_scrolls_a_zoomed_picture_up_to_its_edges() {
        // A 736x552 stage zoomed 2.5x (1840x1380) in a 1280x720 viewer overflows by 280px each side across and 330px
        // each side down.
        let (picture, viewport) = ((1840., 1380.), (1280., 720.));
        // A notch down (100px) moves the picture up, showing more of its bottom.
        assert_eq!(
            zoomed_wheel_offset((0., 0.), (0., 100.), picture, viewport),
            (0., -100.)
        );
        // Shift+wheel's sideways delta moves it left; up moves it back down.
        assert_eq!(
            zoomed_wheel_offset((0., -100.), (100., -100.), picture, viewport),
            (-100., 0.)
        );
        // It stops where its edge meets the viewer's.
        assert_eq!(
            zoomed_wheel_offset((0., -300.), (0., 100.), picture, viewport),
            (0., -330.)
        );
        assert_eq!(
            zoomed_wheel_offset((250., 0.), (-100., 0.), picture, viewport),
            (280., 0.)
        );
        // An axis the zoomed picture does not overflow stays centred.
        assert_eq!(
            zoomed_wheel_offset((0., 0.), (0., 100.), (1840., 600.), viewport),
            (0., 0.)
        );
    }

    #[test]
    fn stepping_wraps_at_both_ends() {
        assert_eq!(step(0, 3, -1), 2);
        assert_eq!(step(2, 3, 1), 0);
        assert_eq!(step(1, 3, 1), 2);
        assert_eq!(step(0, 1, 1), 0);
        assert_eq!(step(0, 0, 1), 0);
    }

    #[test]
    fn a_picture_is_scaled_down_never_up() {
        // The measured case: 400x240 in a 1280x720 window stays 400x240.
        assert_eq!(stage(false, 400, 240, (1280., 720.)), (400, 240));
        assert_eq!(fit(4000, 1000, 1000, 600), (1000, 250));
        assert_eq!(fit(1000, 4000, 1000, 600), (150, 600));
        assert_eq!(fit(100, 100, 100, 100), (100, 100));
    }

    #[test]
    fn the_wider_of_the_two_rooms_wins() {
        // 2000x1000 in 1280x720: the first room is 1232x496 (616 wide), the second 736 by 648.
        let wide = fit(2000, 1000, 1280 - 48, 720 - 176);
        let tall = fit(2000, 1000, 1280 - 544, 720 - 72);
        assert_eq!(wide, (1088, 544));
        assert_eq!(tall, (736, 368));
        assert_eq!(stage(false, 2000, 1000, (1280., 720.)), (1088, 544));
    }

    #[test]
    fn filenames_come_from_the_address() {
        assert_eq!(
            filename_of("https://cdn.example/a/b/cat.png?x=1"),
            "cat.png"
        );
        assert_eq!(filename_of("https://cdn.example/"), "image");
    }

    #[test]
    fn gifv_embeds_preserve_looping_video_src_and_favorite_target() {
        let message = Message::from_value(&serde_json::json!({
            "id": "1568692565136375900",
            "channel_id": "200",
            "content": "https://tenor.com/view/demo-gif-123",
            "timestamp": "2026-11-20T12:00:00+00:00",
            "author": {"id": "1", "username": "alice"},
            "embeds": [{
                "type": "gifv",
                "url": "https://tenor.com/view/demo-gif-123",
                "provider": {"name": "Tenor"},
                "thumbnail": {
                    "url": "https://media.tenor.com/demo/poster.png",
                    "proxy_url": "https://images-ext-1.discordapp.net/external/demo/poster.png",
                    "width": 498,
                    "height": 280
                },
                "video": {
                    "url": "https://media.tenor.com/demo/clip.mp4",
                    "proxy_url": "https://images-ext-1.discordapp.net/external/demo/clip.mp4",
                    "width": 498,
                    "height": 280
                }
            }]
        }))
        .unwrap();
        let items = items_of(&message);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].key, "embed:1568692565136375900:0:thumbnail");
        assert!(items[0].animated);
        assert!(!items[0].is_video);
        assert_eq!(
            items[0].gifv_src.as_deref(),
            Some("https://images-ext-1.discordapp.net/external/demo/clip.mp4")
        );
        let fav = items[0].favorite.as_ref().unwrap();
        assert_eq!(fav.url, "https://tenor.com/view/demo-gif-123");
        assert_eq!(fav.format, 2);
        assert_eq!((fav.width, fav.height), (498, 280));
    }

    #[test]
    fn an_attachment_videos_poster_is_asked_for_at_the_stage_size() {
        let video = Item {
            key: "attachment:9".into(),
            url: "https://cdn.discordapp.com/attachments/2/9/clip.mp4?ex=1&is=2&hm=3".into(),
            proxy: "https://media.discordapp.net/attachments/2/9/clip.mp4?ex=1&is=2&hm=3".into(),
            width: 1920,
            height: 1080,
            filename: "clip.mp4".into(),
            animated: false,
            is_video: true,
            video_src: Some("https://media.discordapp.net/attachments/2/9/clip.mp4?ex=1&is=2&hm=3".into()),
            gifv_src: None,
            favorite: None,
            details: None,
        };
        let items = [video];
        let (key, url) =
            lightbox_fetch_target(&items[0], false, false, false, (1280., 720.), 2.0).unwrap();
        assert_eq!(key, "lightbox:stage:attachment:9");
        let (tw, th) = stage_target_pixels(false, 1920, 1080, (1280., 720.), 2.0);
        assert!(url.contains("format=webp"), "{url}");
        assert!(url.contains(&format!("width={tw}&height={th}")), "{url}");
        assert!(url.contains("ex=1") && url.contains("hm=3"), "{url}");
        // Larger than the message's thumbnail (550 x 350 at most).
        assert!(tw > 550 * 2);
        // An embed's video keeps its own thumbnail.
        let embed = Item {
            key: "embed:1:0:thumbnail".into(),
            ..items[0].clone()
        };
        assert_eq!(
            lightbox_fetch_target(&embed, false, false, false, (1280., 720.), 2.0),
            None
        );
    }

    #[test]
    fn stage_target_and_fetch_key_scale_with_zoom_and_dpi() {
        // Large 4000x3000 photo in 1280x720 at 1x scales down to fit the stage (736x552); at 2x gets 2x stage pixels.
        let s1 = stage_target_pixels(false, 4000, 3000, (1280., 720.), 1.0);
        assert_eq!(s1, (736, 552));
        let s2 = stage_target_pixels(false, 4000, 3000, (1280., 720.), 2.0);
        assert_eq!(s2, (1472, 1104));
        // Small 400x300 photo never scales up beyond its native size.
        assert_eq!(
            stage_target_pixels(false, 400, 300, (1280., 720.), 2.0),
            (400, 300)
        );

        let large = Item {
            key: "attachment:1".into(),
            url: "https://cdn.discordapp.com/attachments/1/2/photo.jpg".into(),
            proxy: "https://media.discordapp.net/attachments/1/2/photo.jpg".into(),
            width: 4000,
            height: 3000,
            filename: "photo.jpg".into(),
            animated: false,
            is_video: false,
            video_src: None,
            gifv_src: None,
            favorite: None,
            details: None,
        };
        let (unzoomed_key, unzoomed_url) =
            lightbox_fetch_target(&large, false, false, false, (1280., 720.), 1.0).unwrap();
        assert_eq!(unzoomed_key, "lightbox:stage:attachment:1");
        assert!(unzoomed_url.contains("width=736&height=552"));
        assert!(!unzoomed_url.contains("quality=lossless"));

        let (zoomed_key, zoomed_url) =
            lightbox_fetch_target(&large, false, true, false, (1280., 720.), 1.0).unwrap();
        assert_eq!(zoomed_key, "lightbox:original:attachment:1");
        assert!(zoomed_url.contains("width=4000&height=3000"));

        let small = Item {
            width: 400,
            height: 300,
            ..large
        };
        let (small_key, small_url) =
            lightbox_fetch_target(&small, false, false, false, (1280., 720.), 1.0).unwrap();
        assert_eq!(small_key, "lightbox:original:attachment:1");
        assert!(small_url.contains("width=400&height=300"));
    }

    #[test]
    fn components_v2_thumbnails_and_gallery_items_open_in_lightbox() {
        let message = Message::from_value(&serde_json::json!({
            "id": "900",
            "channel_id": "200",
            "content": "",
            "flags": dc_state::components::FLAG_IS_COMPONENTS_V2,
            "timestamp": "2026-11-20T12:00:00+00:00",
            "author": {"id": "1", "username": "bot"},
            "components": [
                {
                    "type": 17,
                    "components": [
                        {
                            "type": 9,
                            "components": [{"type": 10, "content": "hi"}],
                            "accessory": {
                                "type": 11,
                                "media": {"url": "https://cdn.example/thumb.png", "width": 128, "height": 128}
                            }
                        },
                        {
                            "type": 12,
                            "items": [
                                {"media": {"url": "https://cdn.example/clip.mp4", "content_type": "video/mp4", "width": 640, "height": 360}},
                                {"media": {"url": "https://cdn.example/photo.png", "width": 800, "height": 600}}
                            ]
                        }
                    ]
                }
            ]
        }))
        .unwrap();
        let items = items_of(&message);
        assert_eq!(items.len(), 3);
        assert!(!items[0].is_video);
        assert!(items[1].is_video);
        assert_eq!(items[1].video_src.as_deref(), Some("https://cdn.example/clip.mp4"));
        assert!(!items[2].is_video);
    }
}
