//! Uploaded image formats, native animation state (619517/652215), and sent-attachment spoiler / sensitive-content
//! obscuring (`ObscureWrapper`, module 302031 + `880150.css`).
use super::{Root, Side, Tip, color, icon, menu};
use crate::parity::Parity;
use dc_state::{Attachment, Id, Message};
use gpui::{
    AnyElement, Context, EntityId, FontWeight, Image, IntoElement, MouseButton, Pixels,
    SharedString, div, img, prelude::*, px, rgba, svg,
};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// Lossless high-resolution CDN URL for custom reaction emojis (`486020.js` DPR-scaled 96px).
pub(super) fn custom_reaction_emoji_url(id: Id, animated: bool, animate_emoji: bool) -> String {
    if animated && animate_emoji {
        format!("https://cdn.discordapp.com/emojis/{id}.webp?size=96&animated=true")
    } else {
        format!("https://cdn.discordapp.com/emojis/{id}.webp?size=96&quality=lossless")
    }
}

/// Assets used by the same message renderer in the timeline, pins and forwarded copies.
pub(super) fn attachment_preview_url(attachment: &Attachment) -> Option<String> {
    let (width, height) = super::fit_media(
        attachment.width.unwrap_or(1),
        attachment.height.unwrap_or(1),
    );
    if attachment.is_image() {
        Some(attachment_url(attachment, width, height))
    } else if attachment.is_video() {
        Some(if reqwest::Url::parse(&attachment.proxy_url).is_ok() {
            scaled_image_url(&attachment.proxy_url, false, width, height)
        } else {
            attachment
                .video_poster_url()
                .unwrap_or_else(|| attachment.proxy_url.clone())
        })
    } else {
        None
    }
}

pub(super) fn wanted(
    message: &Message,
    animate_gifs: bool,
    animate_emoji: bool,
) -> Vec<(String, String)> {
    use dc_markdown::{Kind, parse};

    let mut media = super::embed::wanted(message, animate_gifs);
    media.extend(super::files::wanted(message));
    media.extend(super::stickers::wanted(message));
    media.extend(super::poll::wanted(message));
    media.extend(super::components::wanted(message));
    for attachment in &message.attachments {
        let Some(url) = attachment_preview_url(attachment) else {
            continue;
        };
        media.push((format!("attachment:{}", attachment.id), url));
        if attachment.is_clip() {
            for user in attachment.clip_participants.iter().take(4) {
                let (key, avatar_url) = super::avatar_source(user);
                media.push((key, avatar_url));
            }
            if let (Some(app_id), Some(icon_hash)) = (
                attachment.application_id,
                attachment.application_icon.as_deref(),
            ) {
                media.push((
                    format!("clip-app-icon:{app_id}:{icon_hash}"),
                    format!(
                        "https://cdn.discordapp.com/app-icons/{app_id}/{icon_hash}.png?size=32"
                    ),
                ));
            }
        }
    }
    for block in parse(&message.content) {
        for span in super::block_spans(&block) {
            match &span.kind {
                Kind::Unicode => {
                    if let Some(file) = dc_tokens::emoji_file(&span.text) {
                        media.push((
                            format!("emoji:{}", span.text),
                            format!("{}/assets/{file}", dc_proto::pin::WEBAPP_ORIGIN),
                        ));
                    }
                }
                Kind::Emoji { id, animated, .. } if *animated && animate_emoji => media.push((
                    format!("custom-animated:{id}"),
                    format!("https://cdn.discordapp.com/emojis/{id}.webp?size=96&animated=true"),
                )),
                Kind::Emoji { id, .. } => media.push((
                    format!("custom:{id}"),
                    format!("https://cdn.discordapp.com/emojis/{id}.webp?size=96&quality=lossless"),
                )),
                _ => {}
            }
        }
    }
    // The emoji of the line the reply preview shows of the message it answers (`inline_reply`).
    if let Some(referenced) = &message.referenced {
        for span in dc_markdown::inline_reply(&referenced.content, true) {
            match &span.kind {
                Kind::Unicode => {
                    if let Some(file) = dc_tokens::emoji_file(&span.text) {
                        media.push((
                            format!("emoji:{}", span.text),
                            format!("{}/assets/{file}", dc_proto::pin::WEBAPP_ORIGIN),
                        ));
                    }
                }
                Kind::Emoji { id, .. } => media.push((
                    format!("custom:{id}"),
                    format!("https://cdn.discordapp.com/emojis/{id}.webp?size=96&quality=lossless"),
                )),
                _ => {}
            }
        }
    }
    // The emoji of the soundmoji chips (module 632760), from the sounds the message carries.
    for sound in &message.extra.soundboard_sounds {
        if let Some(id) = &sound.emoji_id {
            media.push((
                format!("custom:{id}"),
                format!("https://cdn.discordapp.com/emojis/{id}.webp?size=96&quality=lossless"),
            ));
        } else if let Some(name) = &sound.emoji_name
            && let Some(file) = dc_tokens::emoji_file(name)
        {
            media.push((
                format!("emoji:{name}"),
                format!("{}/assets/{file}", dc_proto::pin::WEBAPP_ORIGIN),
            ));
        }
    }
    for reaction in &message.reactions {
        if let Some(id) = reaction.emoji_id {
            media.push((
                format!("emoji-id:{id}"),
                custom_reaction_emoji_url(id, reaction.animated, animate_emoji),
            ));
        } else if let Some(file) = dc_tokens::emoji_file(&reaction.name) {
            media.push((
                format!("emoji:{}", reaction.name),
                format!("{}/assets/{file}", dc_proto::pin::WEBAPP_ORIGIN),
            ));
        }
    }
    if let Some(copy) = message.forwarded_copy() {
        // `forwarded_block` renders this copy with the forwarding message's cache keys.
        media.extend(wanted(&copy, animate_gifs, animate_emoji));
    }
    media
}

/// `AttachmentFlags.IS_SPOILER` (`1 << 3`).
pub(super) const ATTACHMENT_FLAG_SPOILER: u64 = 1 << 3;
/// `AttachmentFlags.CONTAINS_EXPLICIT_MEDIA` (`1 << 4`).
pub(super) const ATTACHMENT_FLAG_EXPLICIT: u64 = 1 << 4;
/// `AttachmentFlags.CONTAINS_GORE_CONTENT` (`1 << 6`).
pub(super) const ATTACHMENT_FLAG_GORE: u64 = 1 << 6;
/// `AttachmentFlags.CONTAINS_SELF_HARM_CONTENT` (`1 << 7`).
pub(super) const ATTACHMENT_FLAG_SELF_HARM: u64 = 1 << 7;
/// Default sensitive-content flags obscured for non-authors outside NSFW channels.
pub(super) const ATTACHMENT_HARM_FLAGS_ALL: u64 =
    ATTACHMENT_FLAG_EXPLICIT | ATTACHMENT_FLAG_GORE | ATTACHMENT_FLAG_SELF_HARM;
/// Sensitive-content flags still obscured in NSFW channels (`CONTAINS_EXPLICIT_MEDIA` is exempt).
pub(super) const ATTACHMENT_HARM_FLAGS_NSFW: u64 = ATTACHMENT_FLAG_GORE | ATTACHMENT_FLAG_SELF_HARM;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ObscureKind {
    Spoiler,
    SensitiveContent,
}

/// Resolved `ObscureWrapper` state (`module 302031`, `880150.css`) for one sent attachment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct ObscureWrapper {
    pub(super) attachment_id: Id,
    pub(super) kind: ObscureKind,
    pub(super) hidden: bool,
    pub(super) single_mosaic_item: bool,
    pub(super) over_revealed_video: bool,
}

impl ObscureWrapper {
    pub(super) fn sensitive_toggle_bottom(self) -> f32 {
        if !self.hidden && self.over_revealed_video {
            36.
        } else {
            4.
        }
    }
}

#[derive(Default)]
pub(super) struct ObscureStore {
    revealed_spoilers: HashSet<Id>,
    revealed_sensitive: HashSet<Id>,
}

impl ObscureStore {
    pub(super) fn is_hidden(&self, kind: ObscureKind, attachment_id: Id) -> bool {
        match kind {
            ObscureKind::Spoiler => !self.revealed_spoilers.contains(&attachment_id),
            ObscureKind::SensitiveContent => !self.revealed_sensitive.contains(&attachment_id),
        }
    }

    pub(super) fn reveal_spoiler(&mut self, attachment_id: Id) {
        self.revealed_spoilers.insert(attachment_id);
    }

    pub(super) fn toggle_sensitive(&mut self, attachment_id: Id) -> bool {
        if !self.revealed_sensitive.remove(&attachment_id) {
            self.revealed_sensitive.insert(attachment_id);
            true
        } else {
            false
        }
    }
}

thread_local! {
    static OBSCURE_BY_VIEW: RefCell<HashMap<EntityId, ObscureStore>> = RefCell::new(HashMap::new());
}

/// Pure rule of module 302031 (`getObscureReason`): sensitive-content flags apply to attachments from other users,
/// and spoiler flags / `SPOILER_` prefix apply whenever `spoilers_shown` (`renderSpoilers`) does not reveal them.
pub(super) fn attachment_obscure_kind(
    attachment: &Attachment,
    author_id: Id,
    current_user_id: Option<Id>,
    spoilers_shown: bool,
    enabled_harm_flags: u64,
) -> Option<ObscureKind> {
    if current_user_id != Some(author_id) && (attachment.flags & enabled_harm_flags) != 0 {
        return Some(ObscureKind::SensitiveContent);
    }
    let is_spoiler = (attachment.flags & ATTACHMENT_FLAG_SPOILER) != 0
        || attachment.filename.starts_with("SPOILER_");
    if is_spoiler && !spoilers_shown {
        return Some(ObscureKind::Spoiler);
    }
    None
}

/// The hidden spoiler of an `ObscureWrapper` of type `attachment` (module 302031 `S`, `880150.css`): a cover over the
/// whole box (`spoilerContainer` with `--radius-sm` corners) holding the centred "SPOILER" warning, `padding: 8px 12px`,
/// 20px corners, 15px semibold upper case on `--opacity-black-60` in `--primary-200`; under the pointer
/// `--opacity-black-88` and `--white`. `blur` puts the media under it out of focus (`hiddenSpoiler`'s
/// `--custom-message-attachment-spoiler-blur-radius`, 44px); without it the cover is the box's own
/// `--spoiler-hidden-background` (a File component's card is `opacity: 0` while hidden, `fileHidden_aMNXbv`). The
/// caller adds the click that reveals.
pub(super) fn spoiler_cover(id: &str, blur: bool) -> gpui::Stateful<gpui::Div> {
    let group = SharedString::from(format!("{id}-group"));
    let cover = div()
        .id(SharedString::from(id.to_owned()))
        .group(group.clone())
        .occlude()
        .absolute()
        .inset_0()
        .rounded(px(8.))
        .cursor_pointer()
        .flex()
        .items_center()
        .justify_center();
    let cover = if blur {
        let mut tint = color("--spoiler-hidden-background");
        if tint.a > 0.65 {
            tint.a = 0.45;
        }
        cover.backdrop_blur(px(44.)).bg(tint)
    } else {
        cover
            .bg(color("--spoiler-hidden-background"))
            .hover(|style| style.bg(color("--spoiler-hidden-background-hover")))
    };
    cover.child(
        div()
            .id(SharedString::from(format!("{id}-label")))
            .px(px(12.))
            .py(px(8.))
            .rounded(px(20.))
            .bg(rgba(0x00000099))
            .group_hover(group.clone(), |style| style.bg(rgba(0x000000e0)))
            .text_size(px(15.))
            .line_height(px(18.))
            .font_weight(FontWeight(600.))
            .text_color(color("--primary-200"))
            .group_hover(group, |style| style.text_color(color("--white")))
            .child(dc_intl::t!("F+x38C").to_uppercase()),
    )
}

pub(super) fn attachment_url(attachment: &Attachment, width: u32, height: u32) -> String {
    // Not in the pinned client: FixImagesQuality's full-resolution picture (`plugin_hooks.rs`).
    if let Some(url) = super::plugin_hooks::fixed_image_url(
        &attachment.proxy_url,
        (
            attachment.width.unwrap_or(0),
            attachment.height.unwrap_or(0),
        ),
        attachment.is_animated(),
        false,
    ) {
        return url;
    }
    scaled_image_url(
        &attachment.proxy_url,
        attachment.is_animated(),
        width,
        height,
    )
}

/// `window.devicePixelRatio` (module 835517) as the main window last drew: f32 bits, 1.0 until the first frame.
static PIXEL_RATIO: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0x3f80_0000);

/// Records the main window's scale factor (with the UI zoom); pictures asked for afterwards are sized for it. Returns
/// whether it changed, so the pictures already sized for the old one can be asked for again.
pub(super) fn set_pixel_ratio(ratio: f32) -> bool {
    if !ratio.is_finite() || ratio <= 0. {
        return false;
    }
    PIXEL_RATIO.swap(ratio.to_bits(), std::sync::atomic::Ordering::Relaxed) != ratio.to_bits()
}

/// Whether a picture's address is a media proxy copy sized for the pixel ratio (`scaled_image_url`).
pub(super) fn sized_for_ratio(url: &str) -> bool {
    reqwest::Url::parse(url).is_ok_and(|url| {
        url.host_str() == Some("media.discordapp.net")
            && url.query_pairs().any(|(name, _)| name == "width")
            && url.query_pairs().any(|(name, _)| name == "height")
    })
}

/// The sizes the CDN serves (module 776231), smallest first.
const CDN_SIZES: [u32; 31] = [
    16, 20, 22, 24, 28, 32, 40, 44, 48, 56, 60, 64, 80, 96, 100, 128, 160, 240, 256, 300, 320, 480,
    512, 600, 640, 1024, 1280, 1536, 2048, 3072, 4096,
];

/// The size a custom emoji's copy is asked for at: `getEmojiURL` (486020) asks for the drawn size times
/// `devicePixelRatio`, the first CDN size that holds it. Every place shares one copy of an emoji (`custom:<id>`), so
/// it is the picker's and a jumbo emoji's 48px, which also holds a message's 22px.
const EMOJI_DRAWN: f32 = 48.;

/// A custom emoji's CDN address with its `size` for the screen's pixel ratio, preserving any larger explicit `size`
/// already requested on the URL and keeping other parameters; `None` for any other address.
pub(super) fn emoji_url_at_ratio(url: &str, ratio: f32) -> Option<String> {
    let mut parsed = reqwest::Url::parse(url).ok()?;
    if parsed.host_str() != Some("cdn.discordapp.com") || !parsed.path().starts_with("/emojis/") {
        return None;
    }
    let existing = parsed
        .query_pairs()
        .find(|(name, _)| name == "size")
        .and_then(|(_, value)| value.parse::<u32>().ok())
        .unwrap_or(0);
    let wanted = EMOJI_DRAWN * ratio.max(1.);
    let size = CDN_SIZES
        .iter()
        .copied()
        .find(|size| wanted <= *size as f32)
        .unwrap_or(4096)
        .max(existing);
    let others: Vec<(String, String)> = parsed
        .query_pairs()
        .filter(|(name, _)| name != "size")
        .map(|(name, value)| (name.into_owned(), value.into_owned()))
        .collect();
    parsed
        .query_pairs_mut()
        .clear()
        .append_pair("size", &size.to_string())
        .extend_pairs(others);
    Some(parsed.to_string())
}

pub(super) fn pixel_ratio() -> f32 {
    f32::from_bits(PIXEL_RATIO.load(std::sync::atomic::Ordering::Relaxed))
}

/// Whether `url` is served by Discord's media proxy (`media.discordapp.net`, `images-ext-*.discordapp.net`),
/// the only hosts that accept `width`/`height`/`format`/`quality`/`animated` resize query parameters.
fn is_media_proxy_host(url: &reqwest::Url) -> bool {
    url.host_str().is_some_and(|host| {
        let host = host.trim_end_matches('.').to_ascii_lowercase();
        host == "media.discordapp.net"
            || host.ends_with(".media.discordapp.net")
            || (host.starts_with("images-ext-") && host.ends_with(".discordapp.net"))
    })
}

/// `AE` of module 776231: a picture drawn at `width` by `height` points is asked for at that size times the device
/// pixel ratio, fitted inside 4096 by 4096; direct CDN and external hosts are used as they are.
pub(super) fn scaled_image_url(base: &str, animated: bool, width: u32, height: u32) -> String {
    scaled_image_url_at(base, animated, width, height, pixel_ratio())
}

fn scaled_image_url_at(base: &str, animated: bool, width: u32, height: u32, ratio: f32) -> String {
    let Ok(url) = reqwest::Url::parse(base) else {
        return base.to_owned();
    };
    if !is_media_proxy_host(&url) {
        return base.trim_end_matches(['?', '&']).to_owned();
    }
    let (mut target_w, mut target_h) = (
        f64::from(width) * f64::from(ratio),
        f64::from(height) * f64::from(ratio),
    );
    // `Uj` with 4096: both sides shrink by the same factor until each fits.
    let fit = (4096. / target_w).min(4096. / target_h).min(1.);
    target_w *= fit;
    target_h *= fit;
    image_url(base, animated, target_w as u32, target_h as u32)
}

/// `LazyImage.getFormatQuality` (module 619517): still images convert to WebP (`format=webp`),
/// requesting `quality=lossless` only for PNG and AVIF sources so JPEG photos don't inflate into
/// multi-megabyte lossless WebPs.
fn wants_lossless_webp(url: &reqwest::Url) -> bool {
    let path = url.path().to_ascii_lowercase();
    path.ends_with(".png") || path.ends_with(".avif")
}

/// The proxy address with exactly these pixel dimensions (the viewer asks for the original size).
pub(super) fn image_url(base: &str, animated: bool, width: u32, height: u32) -> String {
    let Ok(mut url) = reqwest::Url::parse(base) else {
        return base.to_owned();
    };
    // Only Discord's media proxy (`media.discordapp.net`, `images-ext-*.discordapp.net`) supports
    // `width`/`height`/`format`/`quality`/`animated` query rewriting. Direct CDN assets (`cdn.discordapp.com`,
    // which use `?size=N`) and external hosts (e.g. `gif.fxtwitter.com`, which rejects added query strings)
    // must be fetched verbatim.
    if !is_media_proxy_host(&url) {
        return base.trim_end_matches(['?', '&']).to_owned();
    }
    let path = url.path().to_ascii_lowercase();
    let is_webp = path.ends_with(".webp");
    let is_avif = path.ends_with(".avif");
    let lossless = !animated && wants_lossless_webp(&url);
    // A proxy URL may already describe a thumbnail. Replace its sizing parameters instead of sending two
    // widths (the proxy can keep the first), while retaining the attachment's signed query.
    let retained: Vec<(String, String)> = url
        .query_pairs()
        .filter(|(key, _)| {
            !matches!(
                key.as_ref(),
                "width" | "height" | "size" | "quality" | "format" | "animated"
            )
        })
        .map(|(key, value)| (key.into_owned(), value.into_owned()))
        .collect();
    url.set_query(None);
    {
        let mut query = url.query_pairs_mut();
        query.extend_pairs(retained);
        if !animated {
            query.append_pair("format", "webp");
            if lossless {
                query.append_pair("quality", "lossless");
            }
        } else {
            // Module 776231 `AE`: animated WebP/AVIF on the media proxy need `animated=true`
            // (otherwise the proxy returns a static single-frame WebP), and AVIF converts to WebP.
            if is_webp || is_avif {
                query.append_pair("animated", "true");
            }
            if is_avif {
                query.append_pair("format", "webp");
            }
        }
        query
            .append_pair("width", &width.to_string())
            .append_pair("height", &height.to_string());
    }
    url.into()
}

impl Root {
    /// Module 619517 `S`: an animated picture plays while `autoPlay` ("Play GIFs when Discord is focused", turned off
    /// by reduced motion, module 955572) or the pointer is on it, and while it is on screen; else its still frame
    /// shows. An animation is a decoded tile of its own (`gif_tiles`); a still picture is the renderer's `img`.
    pub(super) fn media_wants_play(&self, key: &str) -> bool {
        should_play_media(
            self.pref_on("animate_gifs", true),
            crate::ui::motion::reduced(),
            self.hovered_media.as_deref() == Some(key),
        )
    }

    /// The picture of an attachment `size` points large in a box with `radius` corners; `cover` crops it to the box
    /// (the mosaic). The box must be positioned (an animation fills it absolutely).
    pub(super) fn media_image(
        &self,
        image: Arc<Image>,
        key: &str,
        size: (Pixels, Pixels),
        radius: f32,
        cover: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.media_image_frozen(image, key, size, radius, (cover, false), cx)
    }

    fn media_image_frozen(
        &self,
        image: Arc<Image>,
        key: &str,
        size: (Pixels, Pixels),
        radius: f32,
        (cover, frozen): (bool, bool),
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if super::gif_tiles::animated(image.bytes()) {
            let scale = self.ui_scale.get().max(1.);
            let pixels = (
                (f32::from(size.0) * scale).round().max(1.) as u32,
                (f32::from(size.1) * scale).round().max(1.) as u32,
            );
            return self.media_tile(
                &format!("media-{key}"),
                image,
                super::gif_tiles::TileLook {
                    pixels,
                    radius,
                    cover,
                    post: None,
                    wanted: !frozen && self.media_wants_play(key),
                },
                cx,
            );
        }
        let dpr = pixel_ratio().clamp(1.0, 4.0);
        let max_display = f32::from(size.0).max(f32::from(size.1));
        let decode_cap = if max_display.is_finite() && max_display > 0.0 {
            let target = (max_display * dpr * 2.0).ceil() as u32;
            target.max(128).div_ceil(64) * 64
        } else {
            0
        };
        let picture = img(image)
            .w(size.0)
            .h(size.1)
            .rounded(px(radius))
            .max_decode_side(decode_cap);
        // Not in the pinned client: MessageLogger greys a deleted picture until it is hovered
        // (`plugin_hooks/message_logger.rs`).
        let picture = picture.grayscale(
            self.hovered_media.as_deref() != Some(key)
                && key
                    .strip_prefix("attachment:")
                    .and_then(|id| id.parse().ok())
                    .is_some_and(super::plugin_hooks::message_logger_attachment_gray),
        );
        if cover {
            picture
                .object_fit(gpui::ObjectFit::Cover)
                .into_any_element()
        } else {
            picture.into_any_element()
        }
    }

    pub(super) fn media_hover(&mut self, key: &str, inside: bool, cx: &mut Context<Self>) {
        if inside {
            self.hovered_media = Some(key.to_owned());
        } else if self.hovered_media.as_deref() == Some(key) {
            self.hovered_media = None;
        }
        cx.notify();
    }

    fn attachment_enabled_harm_flags(&self) -> u64 {
        if self.current_channel().is_some_and(|channel| channel.nsfw) {
            ATTACHMENT_HARM_FLAGS_NSFW
        } else {
            ATTACHMENT_HARM_FLAGS_ALL
        }
    }

    fn attachment_obscure_state(
        &self,
        message: &Message,
        attachment: &Attachment,
        cx: &Context<Self>,
    ) -> Option<(ObscureKind, bool)> {
        let me = self.stores.current_user.as_ref().map(|user| user.id);
        let kind = attachment_obscure_kind(
            attachment,
            message.author.id,
            me,
            self.spoilers_shown(),
            self.attachment_enabled_harm_flags(),
        )?;
        let view_id = cx.entity_id();
        let hidden = OBSCURE_BY_VIEW.with(|map| {
            map.borrow()
                .get(&view_id)
                .is_none_or(|store| store.is_hidden(kind, attachment.id))
        });
        Some((kind, hidden))
    }

    fn attachment_obscure_wrapper(
        &self,
        message: &Message,
        attachment: &Attachment,
        single_mosaic_item: bool,
        over_revealed_video: bool,
        cx: &Context<Self>,
    ) -> Option<ObscureWrapper> {
        let (kind, hidden) = self.attachment_obscure_state(message, attachment, cx)?;
        Some(ObscureWrapper {
            attachment_id: attachment.id,
            kind,
            hidden,
            single_mosaic_item,
            over_revealed_video,
        })
    }

    fn reveal_spoiler_attachment(&mut self, attachment_id: Id, cx: &mut Context<Self>) {
        let view_id = cx.entity_id();
        OBSCURE_BY_VIEW.with(|map| {
            map.borrow_mut()
                .entry(view_id)
                .or_default()
                .reveal_spoiler(attachment_id);
        });
        cx.notify();
    }

    fn toggle_sensitive_attachment(&mut self, attachment_id: Id, cx: &mut Context<Self>) {
        let view_id = cx.entity_id();
        OBSCURE_BY_VIEW.with(|map| {
            map.borrow_mut()
                .entry(view_id)
                .or_default()
                .toggle_sensitive(attachment_id);
        });
        cx.notify();
    }

    fn attachment_sensitive_toggle_button(
        &self,
        wrapper: ObscureWrapper,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let attachment_id = wrapper.attachment_id;
        let hidden = wrapper.hidden;
        let bottom = wrapper.sensitive_toggle_bottom();
        let button = div()
            .id(SharedString::from(format!(
                "obscure-sensitive-toggle-{attachment_id}"
            )))
            .parity("attachment-sensitive-toggle")
            .occlude()
            .size(px(32.))
            .rounded(px(8.))
            .bg(color("--control-overlay-secondary-background-default"))
            .hover(|style| style.bg(color("--control-overlay-secondary-background-hover")))
            .cursor_pointer()
            .flex()
            .items_center()
            .justify_center()
            .on_click(cx.listener(move |this, _, _, cx| {
                this.tip = None;
                this.toggle_sensitive_attachment(attachment_id, cx);
                cx.stop_propagation();
            }))
            .child(icon(
                if hidden { "eye_slash" } else { "eye" },
                20.,
                "--white",
            ));
        let tipped = self.with_tip(
            format!("obscure-sensitive-tip-{attachment_id}"),
            Tip::text(dc_intl::t!("ex5G9m"), Side::Top),
            button,
            cx,
        );
        div()
            .absolute()
            .right(px(4.))
            .bottom(px(bottom))
            .flex()
            .items_center()
            .gap(px(4.))
            .child(
                div()
                    .id(SharedString::from(format!(
                        "obscure-sensitive-info-{attachment_id}"
                    )))
                    .occlude()
                    .size(px(32.))
                    .rounded(px(8.))
                    .bg(color("--control-overlay-secondary-background-default"))
                    .hover(|style| style.bg(color("--control-overlay-secondary-background-hover")))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon("circle_info", 18., "--white"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.tip = None;
                        let cid = this.channel.unwrap_or(1);
                        this.open_sensitive_media_modal(
                            cid,
                            attachment_id,
                            vec![attachment_id],
                            Vec::new(),
                            cx,
                        );
                        cx.stop_propagation();
                    })),
            )
            .child(tipped)
            .into_any_element()
    }

    fn attachment_obscure_overlay(
        &self,
        wrapper: ObscureWrapper,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let attachment_id = wrapper.attachment_id;
        match (wrapper.kind, wrapper.hidden) {
            (ObscureKind::Spoiler, false) => None,
            (ObscureKind::SensitiveContent, false) => {
                Some(self.attachment_sensitive_toggle_button(wrapper, cx))
            }
            (ObscureKind::Spoiler, true) => Some(
                spoiler_cover(&format!("obscure-spoiler-{attachment_id}"), true)
                    // `parity` makes its element relative (capture builds): the cover goes back over the tile.
                    .parity("attachment-spoiler-cover")
                    .absolute()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.reveal_spoiler_attachment(attachment_id, cx);
                        cx.stop_propagation();
                    }))
                    .into_any_element(),
            ),
            (ObscureKind::SensitiveContent, true) => Some(
                div()
                    .id(SharedString::from(format!(
                        "obscure-sensitive-{attachment_id}"
                    )))
                    .parity("attachment-sensitive-cover")
                    .occlude()
                    .absolute()
                    .inset_0()
                    .rounded(px(8.))
                    .backdrop_blur(px(44.))
                    .bg(color("--spoiler-hidden-background"))
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .rounded(px(8.))
                            .bg(rgba(0x000000d9))
                            .flex()
                            .flex_col()
                            .items_center()
                            .justify_center()
                            .gap(px(8.))
                            .px(px(16.))
                            .child(icon("warning", 24., "--interactive-icon-default"))
                            .when(wrapper.single_mosaic_item, |this| {
                                this.child(
                                    div()
                                        .text_center()
                                        .text_size(px(14.))
                                        .line_height(px(18.))
                                        .font_weight(FontWeight(500.))
                                        .text_color(color("--text-muted"))
                                        .child(dc_intl::t!("SpxcUR")),
                                )
                            }),
                    )
                    .child(self.attachment_sensitive_toggle_button(wrapper, cx))
                    .into_any_element(),
            ),
        }
    }

    /// Single inline video attachment with `ObscureWrapper` (`module 302031`): while hidden, playback is frozen on its
    /// poster frame under the blur/opaque cover; when revealed on a sensitive video, the eye toggle sits at `bottom: 36px`.
    pub(super) fn attachment_video_obscured(
        &self,
        message: &Message,
        attachment: &Attachment,
        size: (Pixels, Pixels),
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match self.attachment_obscure_wrapper(message, attachment, true, true, cx) {
            None => self.attachment_video_player(message, attachment, size, cx),
            Some(wrapper) if !wrapper.hidden => div()
                .relative()
                .w(size.0)
                .h(size.1)
                .child(self.attachment_video_player(message, attachment, size, cx))
                .children(self.attachment_obscure_overlay(wrapper, cx))
                .into_any_element(),
            Some(wrapper) => {
                let key = format!("attachment:{}", attachment.id);
                let poster = self.images.get(&key).cloned();
                if poster.is_none()
                    && let Some(url) = attachment_preview_url(attachment)
                {
                    self.images.want(key.clone(), url);
                }
                div()
                    .id(SharedString::from(format!("attachment-{}", attachment.id)))
                    .relative()
                    .w(size.0)
                    .h(size.1)
                    .rounded(px(8.))
                    .overflow_hidden()
                    .bg(color("--spoiler-hidden-background"))
                    .children(poster.map(|image| {
                        self.media_image_frozen(image, &key, size, 8., (true, true), cx)
                    }))
                    .children(self.attachment_obscure_overlay(wrapper, cx))
                    .into_any_element()
            }
        }
    }

    /// Single image or mosaic cell with `ObscureWrapper` (`module 302031`, `880150.css`).
    pub(super) fn attachment_tile_obscured(
        &self,
        message: &Message,
        attachment: &Attachment,
        size: (Pixels, Pixels),
        mosaic_cell: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let wrapper = self.attachment_obscure_wrapper(message, attachment, !mosaic_cell, false, cx);
        let hidden = wrapper.is_some_and(|w| w.hidden);
        let key = format!("attachment:{}", attachment.id);
        let hovered = key.clone();
        let image = self.images.get(&key).cloned();
        if image.is_none()
            && let Some(url) = attachment_preview_url(attachment)
        {
            self.images.want(key.clone(), url);
        }
        let clicked = message.clone();
        let (url, media_key) = (attachment.url.clone(), key.clone());
        let (w, h) = size;
        let id_prefix = if mosaic_cell { "mosaic" } else { "attachment" };
        let base_bg = if hidden {
            color("--spoiler-hidden-background")
        } else {
            color("--background-base-low")
        };

        let animated_gif = !hidden
            && attachment.is_image()
            && (attachment.is_animated()
                || image
                    .as_ref()
                    .is_some_and(|pic| super::gif_tiles::animated(pic.bytes())));
        let group = SharedString::from(format!("{id_prefix}-grp-{}", attachment.id));
        let favorite_target = animated_gif.then(|| {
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
        let failed = image.is_none() && attachment.is_image() && self.image_has_failed(&key);
        let inner_media = div()
            .relative()
            .size_full()
            .rounded(px(8.))
            .overflow_hidden()
            .children(image.map(|image| {
                self.media_image_frozen(image, &key, (w, h), 8., (mosaic_cell, hidden), cx)
            }))
            .when(failed && !hidden, |this| this.child(self.image_failed(cx)))
            .when(!hidden && attachment.is_clip(), |this| {
                this.child(self.clip_embed_overlay_header(attachment, cx))
            })
            .children((mosaic_cell && !hidden && attachment.is_video()).then(|| {
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        div()
                            .size(px(48.))
                            .rounded_full()
                            .bg(gpui::hsla(0., 0., 0., 0.6))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                svg()
                                    .path("icons/clips_play.svg")
                                    .size(px(24.))
                                    .ml(px(1.))
                                    .mr(px(-1.))
                                    .text_color(gpui::white()),
                            ),
                    )
            }));

        let tile = div()
            .id(SharedString::from(format!("{id_prefix}-{}", attachment.id)))
            // The `<img>`'s or `<video>`'s `alt` (module 548146 `k` and `w`: the attachment's description) is its
            // accessible name.
            .role(if attachment.is_video() {
                gpui::Role::Video
            } else {
                gpui::Role::Image
            })
            // Not in the pinned client: BetterGifAltText (`plugin_hooks/better_gif_alt_text.rs`).
            .when_some(
                super::plugin_hooks::better_gif_alt_text(
                    attachment.content_type.as_deref(),
                    attachment.description.as_deref(),
                    &attachment.url,
                ),
                |this, alt| this.aria_label(alt.into_owned()),
            )
            .group(group.clone())
            .relative()
            .w(w)
            .h(h)
            .when(mosaic_cell, |this| this.flex_none())
            .rounded(px(8.))
            .overflow_hidden()
            .when(!hidden, |this| this.cursor_pointer())
            .bg(base_bg)
            .child(inner_media)
            .when(!hidden, |this| {
                let open_key = key.clone();
                let (hover_msg, press_msg, press_key) =
                    (clicked.clone(), clicked.clone(), key.clone());
                // Not in the pinned client: where the viewer opens from (`motion/media_open.rs`).
                this.child(self.anchor_probe(super::lightbox::source_key(&key)))
                    .children(self.alt_text_overlay(attachment, cx))
                    .children(self.favorite_anything_star(
                        format!("{id_prefix}-fav-any-{}", attachment.id),
                        group.clone(),
                        attachment,
                        cx,
                    ))
                    .children(favorite_target.map(|target| {
                        self.gif_favorite_button(
                            format!("{id_prefix}-gif-fav-{}", attachment.id),
                            group,
                            target,
                            cx,
                        )
                    }))
                    .on_hover(cx.listener(move |this, inside: &bool, _, cx| {
                        this.media_hover(&hovered, *inside, cx);
                        if *inside {
                            this.preload_lightbox_item(&hover_msg, &hovered);
                        }
                    }))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, _| {
                            this.preload_lightbox_item(&press_msg, &press_key);
                        }),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.open_lightbox(&clicked, &open_key, cx);
                    }))
                    .on_mouse_up(
                        MouseButton::Right,
                        cx.listener(move |this, event: &gpui::MouseUpEvent, _, _| {
                            this.menu_hit = Some((
                                event.position,
                                menu::Hit::Media {
                                    url: url.clone(),
                                    key: media_key.clone(),
                                },
                            ));
                        }),
                    )
            })
            .children(wrapper.and_then(|wrapper| self.attachment_obscure_overlay(wrapper, cx)));
        if !hidden
            && attachment.is_image()
            && let Some(tip) = super::plugin_hooks::image_filename_tip(&attachment.url)
        {
            return self
                .with_tip(
                    format!("img-fn-att-{}", attachment.id),
                    super::tooltip::Tip::body(super::tooltip::Body::Text(tip.into()), Side::Top),
                    tile,
                    cx,
                )
                .into_any_element();
        }
        tile.into_any_element()
    }
}

/// The illustration of the Image component's error state (`u` of module 251843, 288x162).
const IMAGE_ERROR_ART: &str = "https://cdn.discordapp.com/assets/content/9704f78db46554d26701d9fdb7e758c796cea63014fb2633f39bec487a3322b6.svg";

impl Root {
    /// The Image component's error state (`N` of module 251843): the picture did not load. `imageErrorWrapper_W6wEGA`
    /// (a centred column, `--space-8` apart and above and below) with the illustration (`imageErrorIllustration`: at
    /// most 160 wide, contained, shrinking first) and "Image failed to load." (`body-sm/medium`, `text-subtle`).
    pub(super) fn image_failed(&self, cx: &mut Context<Self>) -> AnyElement {
        let art = self.images.get(IMAGE_ERROR_ART).cloned();
        if art.is_none() {
            self.want_image(IMAGE_ERROR_ART.to_owned(), IMAGE_ERROR_ART.to_owned(), cx);
        }
        div()
            .absolute()
            .inset_0()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(8.))
            .py(px(8.))
            .overflow_hidden()
            .child(
                div()
                    .min_h(px(0.))
                    .flex_shrink(1.)
                    .w_full()
                    .max_w(px(160.))
                    .flex()
                    .justify_center()
                    .children(art.map(|art| {
                        img(art)
                            .w_full()
                            .max_h_full()
                            .h(px(160. * 162. / 288.))
                            .object_fit(gpui::ObjectFit::Contain)
                    })),
            )
            .child(
                div()
                    .flex_none()
                    .text_size(px(14.))
                    .line_height(px(18.))
                    .font_weight(FontWeight(500.))
                    .text_color(color("--text-subtle"))
                    .child(dc_intl::t!("sAfT1K")),
            )
            .into_any_element()
    }
}

#[cfg(feature = "capture")]
impl Root {
    /// Capture only, memory only (nothing is sent):
    /// - `media local <key> <path>`: a picture file from disk under an image key (`attachment:<id>`), as if it had
    ///   been downloaded;
    /// - `media message <channel> [<attachment id> <file name> <width> <height>]`: a `MESSAGE_CREATE` from the other
    ///   person of a DM, with one picture attachment when given;
    /// - `media typing <channel>`: a `TYPING_START` from that person;
    /// - `media hover <key>|off`: the pointer over an attachment;
    /// - `media state`: the tiles, the DM's read state and the typing list.
    pub(crate) fn script_media(&mut self, words: &[&str], cx: &mut Context<Self>) -> String {
        let other = |root: &Self, channel: u64| {
            root.stores
                .private_channels
                .iter()
                .find(|known| known.id == channel)
                .and_then(|known| known.recipients.first().copied())
        };
        match words {
            ["local", key, path] => match std::fs::read(path) {
                Ok(bytes) => {
                    let format = if bytes.starts_with(b"GIF8") {
                        gpui::ImageFormat::Gif
                    } else if bytes.starts_with(b"RIFF") {
                        gpui::ImageFormat::Webp
                    } else {
                        gpui::ImageFormat::Png
                    };
                    let length = bytes.len();
                    self.images.insert(
                        (*key).to_owned(),
                        Arc::new(Image::from_bytes(format, bytes)),
                    );
                    format!("{key} {length} bytes")
                }
                Err(error) => format!("{key}: {error}"),
            },
            ["message", channel, rest @ ..] => {
                let Some((channel, author)) = channel
                    .parse::<u64>()
                    .ok()
                    .and_then(|channel| Some((channel, other(self, channel)?)))
                else {
                    return "no such DM".into();
                };
                let id = dc_state::read_state::snowflake_at(
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map_or(0, |elapsed| elapsed.as_millis() as u64),
                );
                let attachments = match rest {
                    [attachment, name, width, height] => serde_json::json!([{
                        "id": attachment, "filename": name, "size": 1000,
                        "url": format!("https://cdn.discordapp.com/attachments/{channel}/{attachment}/{name}"),
                        "proxy_url": format!("https://media.discordapp.net/attachments/{channel}/{attachment}/{name}"),
                        "width": width.parse::<u64>().unwrap_or(1),
                        "height": height.parse::<u64>().unwrap_or(1),
                        "content_type": "image/gif",
                    }]),
                    _ => serde_json::json!([]),
                };
                let author = self.stores.users.get(&author).cloned();
                let data = serde_json::json!({
                    "id": id.to_string(), "channel_id": channel.to_string(), "type": 0,
                    "content": if attachments.as_array().is_some_and(|list| list.is_empty()) { "hello" } else { "" },
                    "author": {
                        "id": author.as_ref().map_or(String::new(), |user| user.id.to_string()),
                        "username": author.as_ref().map_or(String::new(), |user| user.username.clone()),
                        "discriminator": "0", "avatar": author.as_ref().and_then(|user| user.avatar.clone()),
                    },
                    "attachments": attachments, "embeds": [], "mentions": [], "mention_roles": [],
                    "timestamp": chrono::Utc::now().to_rfc3339(), "edited_timestamp": null,
                    "pinned": false, "mention_everyone": false, "tts": false,
                });
                self.update(
                    crate::net::Update::Dispatch {
                        name: "MESSAGE_CREATE".into(),
                        data,
                    },
                    cx,
                );
                format!("message {id}")
            }
            ["typing", channel] => {
                let Some((channel, user)) = channel
                    .parse::<u64>()
                    .ok()
                    .and_then(|channel| Some((channel, other(self, channel)?)))
                else {
                    return "no such DM".into();
                };
                self.update(
                    crate::net::Update::Dispatch {
                        name: "TYPING_START".into(),
                        data: serde_json::json!({
                            "channel_id": channel.to_string(), "user_id": user.to_string(),
                            "timestamp": chrono::Utc::now().timestamp(),
                        }),
                    },
                    cx,
                );
                "typing".into()
            }
            ["hover", "off"] => {
                self.hovered_media = None;
                "hover off".into()
            }
            ["hover", key] => {
                self.hovered_media = Some((*key).to_owned());
                format!("hover {key}")
            }
            ["state"] => {
                let dms: Vec<String> = self
                    .stores
                    .private_channels
                    .iter()
                    .take(4)
                    .map(|channel| {
                        format!(
                            "{}: mentions={} typing={:?}",
                            channel.id,
                            self.stores.read_states.mentions(channel.id),
                            self.stores
                                .typing_users(channel.id, std::time::Instant::now())
                                .len()
                        )
                    })
                    .collect();
                format!(
                    "open={:?} dms=[{}] tiles=[{}]",
                    self.channel,
                    dms.join(", "),
                    self.gif_tiles.borrow().len()
                )
            }
            _ => "usage: media local|message|typing|hover|state".into(),
        }
    }
}

/// `(autoPlay || hasMouseOver) && shouldAnimate` with `autoPlay` the setting unless reduced motion overrides it.
pub(super) fn should_play_media(setting: bool, reduced: bool, hovered: bool) -> bool {
    (setting && !reduced) || hovered
}

/// Module `478531` (`ClipEmbedOverlayHeader`): title fallback to `Cyxddp` ("Untitled").
pub(crate) fn clip_display_title(attachment: &Attachment) -> String {
    attachment
        .title
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| dc_intl::t("Cyxddp").to_owned())
}

/// Module `478531` / `331446`: up to 4 visible participant avatars + overflow count.
pub(crate) fn clip_participants_split(
    participants: &[dc_state::User],
) -> (&[dc_state::User], usize) {
    let shown = participants.len().min(4);
    (&participants[..shown], participants.len().saturating_sub(4))
}

/// Module `331446` (`CJ0I6C`): `"{count, plural, one {# more participant} other {# more participants}}"`.
pub(crate) fn clip_overflow_label(extra: usize) -> String {
    dc_intl::format("CJ0I6C", &[("count", dc_intl::Arg::Num(extra as f64))])
}

/// Formats an ISO-8601 `clip_created_at` date as `MMM D, YYYY` for `478531` metadata.
fn format_clip_date(raw: &str) -> String {
    chrono::DateTime::parse_from_rfc3339(raw)
        .map(|dt| {
            dt.with_timezone(&chrono::Local)
                .format("%b %-d, %Y")
                .to_string()
        })
        .unwrap_or_else(|_| raw.to_owned())
}

/// Open `ClipParticipantsList` popout state (`331446` inside `478531`).
#[derive(Clone, Debug)]
pub(super) struct ClipParticipantsPopout {
    pub attachment_id: Id,
    pub participants: Vec<dc_state::User>,
    pub anchor: gpui::Bounds<gpui::Pixels>,
}

impl Root {
    /// Module `478531` (`ClipEmbedOverlayHeader`, `_fWPGCD`): top overlay gradient over shared clip
    /// video attachments showing the experimental clips icon (`/fgfWh` tooltip), title (`Cyxddp`),
    /// game icon/name + date metadata, and up to 4 participant avatars + `+N` overflow pill (`331446`).
    pub(super) fn clip_embed_overlay_header(
        &self,
        attachment: &Attachment,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let att_id = attachment.id;
        let title = clip_display_title(attachment);
        let app_icon = attachment
            .application_id
            .zip(attachment.application_icon.as_deref())
            .and_then(|(id, hash)| {
                self.images
                    .get(&format!("clip-app-icon:{id}:{hash}"))
                    .cloned()
            });
        let date_text = attachment.clip_created_at.as_deref().map(format_clip_date);
        let has_meta = attachment.application_name.is_some() || date_text.is_some();
        let (shown_users, extra) = clip_participants_split(&attachment.clip_participants);

        let mut avatars = div()
            .id(SharedString::from(format!("clip-participants-{att_id}")))
            .aria_label(dc_intl::t("WTozwe"))
            .flex_none()
            .flex()
            .items_center();
        for (idx, user) in shown_users.iter().enumerate() {
            let uid = user.id;
            let anchor_key = format!("clip-participant-{att_id}-{uid}");
            let anchor_click = anchor_key.clone();
            let pic = self.images.get(&super::avatar_source(user).0).cloned();
            let overlap = if idx + 1 < shown_users.len() || extra > 0 {
                px(-6.)
            } else {
                px(0.)
            };
            let avatar_btn = div()
                .id(SharedString::from(format!("clip-av-{att_id}-{uid}")))
                .relative()
                .mr(overlap)
                .size(px(24.))
                .rounded_full()
                .border_2()
                .border_color(gpui::rgba(0x070709ff))
                .bg(color("--background-surface-high"))
                .overflow_hidden()
                .cursor_pointer()
                .child(self.anchor_probe(anchor_key))
                .when_some(pic, |el, pic| {
                    el.child(gpui::img(pic).size(px(20.)).rounded_full())
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    let bounds = this
                        .tip_anchors
                        .borrow()
                        .get(anchor_click.as_str())
                        .copied();
                    if let Some(bounds) = bounds {
                        this.open_profile(uid, bounds, false, cx);
                    }
                }));
            avatars = avatars.child(self.with_tip(
                format!("clip-av-tip-{att_id}-{uid}"),
                super::tooltip::Tip::body(
                    super::tooltip::Body::Text(SharedString::from(self.dm_display_name(user))),
                    super::tooltip::Side::Top,
                ),
                avatar_btn,
                cx,
            ));
        }
        if extra > 0 {
            let all_users = attachment.clip_participants.clone();
            let overflow_anchor = format!("clip-overflow-{att_id}");
            let overflow_click = overflow_anchor.clone();
            let overflow_btn = div()
                .id(SharedString::from(format!("clip-more-{att_id}")))
                .relative()
                .h(px(24.))
                .min_w(px(24.))
                .px(px(6.))
                .rounded_full()
                .bg(gpui::rgba(0x00000099))
                .border_2()
                .border_color(gpui::rgba(0x070709ff))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .text_size(px(12.))
                .line_height(px(16.))
                .font_weight(FontWeight(500.))
                .text_color(gpui::white())
                .child(self.anchor_probe(overflow_anchor))
                .child(format!("+{extra}"))
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    let bounds = this
                        .tip_anchors
                        .borrow()
                        .get(overflow_click.as_str())
                        .copied();
                    if let Some(anchor) = bounds {
                        let same = this
                            .clip_participants_popout
                            .as_ref()
                            .is_some_and(|p| p.attachment_id == att_id);
                        this.clip_participants_popout = if same {
                            None
                        } else {
                            Some(ClipParticipantsPopout {
                                attachment_id: att_id,
                                participants: all_users.clone(),
                                anchor,
                            })
                        };
                        cx.notify();
                    }
                }));
            avatars = avatars.child(self.with_tip(
                format!("clip-more-tip-{att_id}"),
                super::tooltip::Tip::body(
                    super::tooltip::Body::Text(SharedString::from(clip_overflow_label(extra))),
                    super::tooltip::Side::Top,
                ),
                overflow_btn,
                cx,
            ));
        }

        div()
            .id(SharedString::from(format!("clip-overlay-header-{att_id}")))
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .rounded_t(px(8.))
            .overflow_hidden()
            .child(
                // `.overlayGradient_fWPGCD`
                div().absolute().inset_0().bg(gpui::linear_gradient(
                    180.,
                    gpui::linear_color_stop(gpui::rgba(0x070709ff), 0.),
                    gpui::linear_color_stop(gpui::rgba(0x07070900), 1.),
                )),
            )
            .child(
                // `.overlayContent_fWPGCD`
                div()
                    .relative()
                    .px(px(12.))
                    .pt(px(12.))
                    .pb(px(30.))
                    .flex()
                    .items_start()
                    .justify_between()
                    .gap(px(12.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(4.))
                                    .child(
                                        self.with_tip(
                                            format!("clip-exp-tip-{att_id}"),
                                            super::tooltip::Tip::text(
                                                dc_intl::t("/fgfWh"),
                                                super::tooltip::Side::Top,
                                            ),
                                            div()
                                                .id(SharedString::from(format!(
                                                    "clip-icon-{att_id}"
                                                )))
                                                .flex_none()
                                                .child(
                                                    svg()
                                                        .path("icons/clips_clips.svg")
                                                        .size(px(16.))
                                                        .text_color(gpui::white()),
                                                ),
                                            cx,
                                        ),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .text_size(px(16.))
                                            .line_height(px(20.))
                                            .font_weight(FontWeight(600.))
                                            .text_color(color("--text-overlay-light"))
                                            .child(title),
                                    ),
                            )
                            .when(has_meta, |col| {
                                col.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(4.))
                                        .opacity(0.7)
                                        .text_size(px(14.))
                                        .line_height(px(18.))
                                        .text_color(gpui::white())
                                        .when_some(app_icon, |row, pic| {
                                            row.child(
                                                gpui::img(pic)
                                                    .flex_none()
                                                    .size(px(16.))
                                                    .rounded(px(4.)),
                                            )
                                        })
                                        .when_some(
                                            attachment.application_name.clone(),
                                            |row, app| row.child(div().truncate().child(app)),
                                        )
                                        .when(
                                            attachment.application_name.is_some()
                                                && date_text.is_some(),
                                            |row| row.child("\u{00b7}"),
                                        )
                                        .when_some(date_text, |row, d| row.child(d)),
                                )
                            }),
                    )
                    .when(!shown_users.is_empty(), |row| row.child(avatars)),
            )
            .into_any_element()
    }

    /// Module `331446` (`ClipParticipantsList` popout): full participant list opened by the `+N` pill.
    pub(super) fn clip_participants_popout_layer(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let open = self.clip_participants_popout.as_ref()?;
        let left = open
            .anchor
            .left()
            .min((px(self.viewport.0) - px(228.)).max(px(8.)));
        let top = open.anchor.bottom() + px(6.);
        let mut rows = div()
            .id("clip-participants-popout-list")
            .max_h(px(240.))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(2.));
        for user in &open.participants {
            let uid = user.id;
            let anchor = open.anchor;
            let pic = self.images.get(&super::avatar_source(user).0).cloned();
            let name = self.dm_display_name(user);
            rows = rows.child(
                div()
                    .id(SharedString::from(format!("clip-popout-user-{uid}")))
                    .px(px(8.))
                    .py(px(6.))
                    .rounded(px(4.))
                    .cursor_pointer()
                    .hover(|s| s.bg(color("--background-mod-subtle")))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex_none()
                            .size(px(24.))
                            .rounded_full()
                            .overflow_hidden()
                            .bg(color("--background-surface-higher"))
                            .when_some(pic, |el, pic| {
                                el.child(gpui::img(pic).size(px(24.)).rounded_full())
                            }),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(14.))
                            .line_height(px(18.))
                            .font_weight(FontWeight(500.))
                            .text_color(color("--text-default"))
                            .child(name),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.clip_participants_popout = None;
                        this.open_profile(uid, anchor, false, cx);
                    })),
            );
        }
        Some(
            gpui::deferred(
                div()
                    .id("clip-participants-popout")
                    .aria_label(dc_intl::t("WTozwe"))
                    .occlude()
                    .absolute()
                    .left(left)
                    .top(top)
                    .w(px(220.))
                    .p(px(8.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(color("--border-subtle"))
                    .bg(color("--background-surface-high"))
                    .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                        this.clip_participants_popout = None;
                        cx.notify();
                    }))
                    .child(
                        div()
                            .px(px(8.))
                            .pb(px(6.))
                            .text_size(px(12.))
                            .line_height(px(16.))
                            .font_weight(FontWeight(600.))
                            .text_color(color("--text-muted"))
                            .child(dc_intl::t("WTozwe")),
                    )
                    .child(rows),
            )
            .with_priority(3)
            .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unloaded_message_assets_include_files_embeds_and_forwarded_pictures() {
        let message = Message::from_value(&serde_json::json!({
            "id": "101", "channel_id": "102",
            "timestamp": "2026-11-15T12:00:00Z",
            "author": {"id": "103", "username": "fixture"},
            "content": "<a:wave:104>",
            "attachments": [
                {"id": "105", "filename": "notes.txt", "url": "https://example.test/notes.txt", "size": 40},
                {"id": "106", "content_type": "image/png", "filename": "image.png", "url": "https://example.test/image.png", "proxy_url": "https://example.test/image.png", "width": 640, "height": 480}
            ],
            "embeds": [{"type": "rich", "thumbnail": {"url": "https://example.test/thumb.png", "width": 80, "height": 80}}],
            "message_reference": {"type": 1, "message_id": "107", "channel_id": "102"},
            "message_snapshots": [{"message": {
                "content": "<:static:108>",
                "attachments": [{"id": "109", "content_type": "image/png", "filename": "forward.png", "url": "https://example.test/forward.png", "proxy_url": "https://example.test/forward.png", "width": 100, "height": 100}]
            }}]
        })).unwrap();
        let assets = wanted(&message, true, true);
        for key in [
            "text:105",
            "attachment:106",
            "attachment:109",
            "custom-animated:104",
            "custom:108",
        ] {
            assert!(
                assets.iter().any(|(found, _)| found == key),
                "missing {key}"
            );
        }
        assert!(assets.iter().any(|(_, url)| url.contains("thumb.png")));
        assert!(
            wanted(&message, false, false)
                .iter()
                .any(|(key, url)| { key == "custom:104" && !url.contains("animated=true") })
        );
    }

    /// Module 776231 `AE`: the drawn size times the device pixel ratio, fitted in 4096, and the CDN left alone.
    #[test]
    fn thumbnails_are_asked_for_at_the_screen_pixel_size() {
        let proxy = "https://media.discordapp.net/attachments/1/2/a.png?ex=1";
        let at = |ratio: f32, w: u32, h: u32| {
            let url = reqwest::Url::parse(&scaled_image_url_at(proxy, false, w, h, ratio)).unwrap();
            let get = |name: &str| {
                url.query_pairs()
                    .find(|(key, _)| key == name)
                    .map(|(_, value)| value.parse::<u32>().unwrap())
            };
            (get("width").unwrap(), get("height").unwrap())
        };
        assert_eq!(at(1.0, 400, 300), (400, 300));
        assert_eq!(at(1.25, 400, 300), (500, 375));
        assert_eq!(at(2.0, 550, 350), (1100, 700));
        assert_eq!(
            at(2.0, 3000, 1500),
            (4096, 2048),
            "fitted inside 4096 with the same ratio"
        );
        let cdn = "https://cdn.discordapp.com/attachments/1/2/a.png";
        assert_eq!(scaled_image_url_at(cdn, false, 400, 300, 2.0), cdn);
    }

    #[test]
    fn only_media_proxy_copies_sized_for_the_ratio_are_asked_for_again() {
        let proxy = "https://media.discordapp.net/attachments/1/2/a.png";
        let sized = scaled_image_url_at(proxy, false, 280, 350, 2.0);
        assert!(sized_for_ratio(&sized));
        assert!(!sized_for_ratio(
            "https://cdn.discordapp.com/attachments/1/2/a.png"
        ));
        assert!(!sized_for_ratio(
            "https://cdn.discordapp.com/avatars/1/a.webp?size=80"
        ));
        assert!(!set_pixel_ratio(f32::NAN));
    }

    #[test]
    fn custom_emoji_are_asked_for_at_the_screen_s_ratio_and_nothing_else_changes() {
        let at = |url: &str, ratio| emoji_url_at_ratio(url, ratio);
        assert_eq!(
            at("https://cdn.discordapp.com/emojis/7.webp?size=48", 1.).as_deref(),
            Some("https://cdn.discordapp.com/emojis/7.webp?size=48")
        );
        assert_eq!(
            at(
                "https://cdn.discordapp.com/emojis/7.webp?size=32&animated=true",
                2.
            )
            .as_deref(),
            Some("https://cdn.discordapp.com/emojis/7.webp?size=96&animated=true")
        );
        assert_eq!(
            at("https://cdn.discordapp.com/emojis/7.gif?size=48", 1.25).as_deref(),
            Some("https://cdn.discordapp.com/emojis/7.gif?size=60")
        );
        assert_eq!(
            at(
                "https://cdn.discordapp.com/emojis/7.webp?size=96&quality=lossless",
                1.
            )
            .as_deref(),
            Some("https://cdn.discordapp.com/emojis/7.webp?size=96&quality=lossless")
        );
        assert_eq!(
            at(
                "https://cdn.discordapp.com/emojis/7.webp?size=96&quality=lossless",
                3.
            )
            .as_deref(),
            Some("https://cdn.discordapp.com/emojis/7.webp?size=160&quality=lossless")
        );
        assert_eq!(
            at("https://cdn.discordapp.com/avatars/1/a.webp?size=48", 2.),
            None
        );
        assert_eq!(
            at("https://media.discordapp.net/emojis/7.webp?size=48", 2.),
            None
        );
    }

    #[test]
    fn viewer_size_replaces_thumbnail_parameters_without_losing_signatures() {
        let result = image_url(
            "https://media.discordapp.net/attachments/a/b.png?ex=abc&hm=def&width=240&height=120&format=webp&quality=low",
            false,
            1920,
            960,
        );
        let url = reqwest::Url::parse(&result).unwrap();
        let pairs: Vec<_> = url.query_pairs().collect();
        assert_eq!(pairs.iter().filter(|(key, _)| key == "width").count(), 1);
        assert!(
            pairs
                .iter()
                .any(|(key, value)| key == "width" && value == "1920")
        );
        assert!(
            pairs
                .iter()
                .any(|(key, value)| key == "ex" && value == "abc")
        );
        assert!(
            pairs
                .iter()
                .any(|(key, value)| key == "hm" && value == "def")
        );
        let animated = image_url(&result, true, 960, 480);
        assert!(!animated.contains("format="));
        assert!(!animated.contains("quality="));
        let cdn_avatar = "https://cdn.discordapp.com/avatars/1/abc.webp?size=1024";
        assert_eq!(image_url(cdn_avatar, false, 512, 512), cdn_avatar);
    }

    #[test]
    fn external_urls_are_not_rewritten_and_animated_proxy_webp_sets_animated_true() {
        let external = "https://gif.fxtwitter.com/tweet_video/HVwdgUnXQAA-ACH.webp";
        assert_eq!(image_url(external, false, 400, 342), external);
        assert_eq!(image_url(external, true, 400, 342), external);
        assert_eq!(scaled_image_url_at(external, false, 400, 342, 2.0), external);

        let external_with_query = "https://example.com/pic.webp?token=123";
        assert_eq!(
            image_url(external_with_query, false, 300, 200),
            external_with_query
        );

        let ext_proxy_webp = "https://images-ext-1.discordapp.net/external/sig/https/gif.fxtwitter.com/tweet_video/HVwdgUnXQAA-ACH.webp";
        assert_eq!(
            image_url(ext_proxy_webp, true, 400, 342),
            format!("{ext_proxy_webp}?animated=true&width=400&height=342")
        );
        assert_eq!(
            image_url(ext_proxy_webp, false, 400, 342),
            format!("{ext_proxy_webp}?format=webp&width=400&height=342")
        );

        let ext_proxy_avif = "https://images-ext-2.discordapp.net/external/sig/https/example.com/clip.avif?animated=false";
        assert_eq!(
            image_url(ext_proxy_avif, true, 400, 300),
            "https://images-ext-2.discordapp.net/external/sig/https/example.com/clip.avif?animated=true&format=webp&width=400&height=300"
        );
    }

    fn sample_attachment(filename: &str, flags: u64, proxy_url: &str) -> Attachment {
        let value = serde_json::json!({
            "id": "100",
            "channel_id": "200",
            "type": 0,
            "content": "",
            "timestamp": "2026-01-01T00:00:00Z",
            "author": {"id": "300", "username": "ada"},
            "attachments": [{
                "id": "1",
                "filename": filename,
                "size": 10,
                "url": "",
                "proxy_url": proxy_url,
                "content_type": "image/gif",
                "width": 160,
                "height": 96,
                "flags": flags,
            }],
        });
        Message::from_value(&value)
            .expect("valid message")
            .attachments
            .into_iter()
            .next()
            .expect("one attachment")
    }

    #[test]
    fn a_gif_plays_by_the_setting_or_under_the_pointer() {
        assert!(should_play_media(true, false, false));
        assert!(!should_play_media(false, false, false));
        assert!(should_play_media(false, false, true));
        // Reduced motion turns the setting off (module 955572); the pointer still plays it.
        assert!(!should_play_media(true, true, false));
        assert!(should_play_media(true, true, true));
    }

    #[test]
    fn animated_uploads_keep_their_format_and_signed_queries() {
        let mut attachment = sample_attachment(
            "motion.GIF",
            32,
            "https://media.discordapp.net/attachments/1/2/motion.gif?signature=preserve&",
        );
        let url = reqwest::Url::parse(&attachment_url(&attachment, 160, 96)).unwrap();
        let pairs: std::collections::HashMap<_, _> = url.query_pairs().collect();
        assert_eq!(pairs.get("signature").unwrap(), "preserve");
        assert_eq!(pairs.get("width").unwrap(), "160");
        assert!(!pairs.contains_key("format"));
        attachment.filename = "motion.webp".into();
        assert!(attachment.is_animated());
        attachment.flags = 0;
        assert!(!attachment.is_animated());
        attachment.proxy_url = "https://media.discordapp.net/attachments/1/2/static.webp".into();
        let url = attachment_url(&attachment, 160, 96);
        assert!(url.contains("?format=webp&width=160&height=96"));
        assert!(!url.contains("quality=lossless"));

        for photo in [
            "https://media.discordapp.net/attachments/1/2/photo.jpg",
            "https://media.discordapp.net/attachments/1/2/photo.JPEG",
        ] {
            attachment.proxy_url = photo.into();
            let u = attachment_url(&attachment, 320, 240);
            assert!(u.contains("?format=webp&width=320&height=240"));
            assert!(!u.contains("quality=lossless"));
        }

        for lossless in [
            "https://media.discordapp.net/attachments/1/2/shot.png",
            "https://media.discordapp.net/attachments/1/2/shot.AVIF",
        ] {
            attachment.proxy_url = lossless.into();
            let u = attachment_url(&attachment, 320, 240);
            assert!(u.contains("?format=webp&quality=lossless&width=320&height=240"));
        }
    }

    #[test]
    fn obscure_kind_handles_spoilers_harm_flags_nsfw_and_author_exemption() {
        let plain = sample_attachment("cat.png", 0, "https://example.com/cat.png");
        assert_eq!(
            attachment_obscure_kind(&plain, 300, Some(999), false, ATTACHMENT_HARM_FLAGS_ALL),
            None
        );

        let spoiler_flag =
            sample_attachment("cat.png", ATTACHMENT_FLAG_SPOILER, "https://example.com/a");
        assert_eq!(
            attachment_obscure_kind(
                &spoiler_flag,
                300,
                Some(300),
                false,
                ATTACHMENT_HARM_FLAGS_ALL
            ),
            Some(ObscureKind::Spoiler)
        );
        assert_eq!(
            attachment_obscure_kind(
                &spoiler_flag,
                300,
                Some(999),
                true,
                ATTACHMENT_HARM_FLAGS_ALL
            ),
            None
        );

        let spoiler_prefix = sample_attachment("SPOILER_cat.png", 0, "https://example.com/b");
        assert_eq!(
            attachment_obscure_kind(
                &spoiler_prefix,
                300,
                Some(999),
                false,
                ATTACHMENT_HARM_FLAGS_ALL
            ),
            Some(ObscureKind::Spoiler)
        );

        for flag in [
            ATTACHMENT_FLAG_EXPLICIT,
            ATTACHMENT_FLAG_GORE,
            ATTACHMENT_FLAG_SELF_HARM,
        ] {
            let harm = sample_attachment("warn.png", flag, "https://example.com/warn.png");
            assert_eq!(
                attachment_obscure_kind(&harm, 300, Some(999), true, ATTACHMENT_HARM_FLAGS_ALL),
                Some(ObscureKind::SensitiveContent)
            );
            // Author's own uploads are exempt from sensitive-content obscuring.
            assert_eq!(
                attachment_obscure_kind(&harm, 300, Some(300), true, ATTACHMENT_HARM_FLAGS_ALL),
                None
            );
        }

        // In NSFW channels explicit (`16`) is exempt, while gore (`64`) and self-harm (`128`) stay obscured.
        let explicit = sample_attachment(
            "nsfw.png",
            ATTACHMENT_FLAG_EXPLICIT,
            "https://example.com/n",
        );
        assert_eq!(
            attachment_obscure_kind(&explicit, 300, Some(999), false, ATTACHMENT_HARM_FLAGS_NSFW),
            None
        );
        let gore = sample_attachment("gore.png", ATTACHMENT_FLAG_GORE, "https://example.com/g");
        assert_eq!(
            attachment_obscure_kind(&gore, 300, Some(999), false, ATTACHMENT_HARM_FLAGS_NSFW),
            Some(ObscureKind::SensitiveContent)
        );

        // Sensitive content takes priority over spoiler when both flags are set for non-authors.
        let both = sample_attachment(
            "SPOILER_warn.png",
            ATTACHMENT_FLAG_SPOILER | ATTACHMENT_FLAG_EXPLICIT,
            "https://example.com/both.png",
        );
        assert_eq!(
            attachment_obscure_kind(&both, 300, Some(999), false, ATTACHMENT_HARM_FLAGS_ALL),
            Some(ObscureKind::SensitiveContent)
        );
        assert_eq!(
            attachment_obscure_kind(&both, 300, Some(300), false, ATTACHMENT_HARM_FLAGS_ALL),
            Some(ObscureKind::Spoiler)
        );
    }

    #[test]
    fn obscure_store_reveals_spoilers_one_way_and_toggles_sensitive_content() {
        let mut store = ObscureStore::default();
        assert!(store.is_hidden(ObscureKind::Spoiler, 77));
        store.reveal_spoiler(77);
        assert!(!store.is_hidden(ObscureKind::Spoiler, 77));
        store.reveal_spoiler(77);
        assert!(!store.is_hidden(ObscureKind::Spoiler, 77));
        assert!(store.is_hidden(ObscureKind::Spoiler, 78));

        assert!(store.is_hidden(ObscureKind::SensitiveContent, 88));
        assert!(store.toggle_sensitive(88));
        assert!(!store.is_hidden(ObscureKind::SensitiveContent, 88));
        assert!(!store.toggle_sensitive(88));
        assert!(store.is_hidden(ObscureKind::SensitiveContent, 88));

        let hidden_video = ObscureWrapper {
            attachment_id: 88,
            kind: ObscureKind::SensitiveContent,
            hidden: true,
            single_mosaic_item: true,
            over_revealed_video: true,
        };
        assert_eq!(hidden_video.sensitive_toggle_bottom(), 4.);
        let revealed_video = ObscureWrapper {
            hidden: false,
            ..hidden_video
        };
        assert_eq!(revealed_video.sensitive_toggle_bottom(), 36.);
        let revealed_image = ObscureWrapper {
            over_revealed_video: false,
            ..revealed_video
        };
        assert_eq!(revealed_image.sensitive_toggle_bottom(), 4.);
    }

    #[test]
    fn obscure_wrapper_tokens_resolve_cleanly() {
        for token in [
            "--spoiler-hidden-background",
            "--primary-200",
            "--white",
            "--interactive-icon-default",
            "--text-muted",
            "--control-overlay-secondary-background-default",
            "--control-overlay-secondary-background-hover",
        ] {
            let _ = color(token);
        }
    }

    #[test]
    fn clip_overlay_header_parses_metadata_and_participant_overflow() {
        let raw = serde_json::json!({
            "id": "901",
            "filename": "boss_fight.mp4",
            "url": "https://cdn.discordapp.com/attachments/1/901/boss_fight.mp4",
            "proxy_url": "https://media.discordapp.net/attachments/1/901/boss_fight.mp4",
            "content_type": "video/mp4",
            "width": 1920,
            "height": 1080,
            "size": 1024,
            "flags": 4,
            "title": "Clutch Ace",
            "clip_created_at": "2026-10-12T18:30:00Z",
            "application": { "id": "42", "name": "Starfall", "icon": "abc" },
            "clip_participants": [
                { "id": "1", "username": "a" },
                { "id": "2", "username": "b" },
                { "id": "3", "username": "c" },
                { "id": "4", "username": "d" },
                { "id": "5", "username": "e" }
            ]
        });
        let att = Attachment::from_value(&raw).unwrap();
        assert!(att.is_clip());
        assert_eq!(clip_display_title(&att), "Clutch Ace");
        assert_eq!(att.application_name.as_deref(), Some("Starfall"));
        let (shown, extra) = clip_participants_split(&att.clip_participants);
        assert_eq!(shown.len(), 4);
        assert_eq!(extra, 1);
        assert!(clip_overflow_label(1).contains("1"));
        assert!(clip_overflow_label(3).contains("3"));
        assert!(!dc_intl::t("/fgfWh").is_empty());

        let mut untitled = att;
        untitled.title = Some("   ".into());
        assert_eq!(clip_display_title(&untitled), dc_intl::t("Cyxddp"));
    }
}
