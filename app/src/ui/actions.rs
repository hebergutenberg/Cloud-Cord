//! What the message menu's and hover bar's entries do, beyond the ones `menu.rs` handles inline.

use super::Root;
use super::menu::Action;
use dc_state::Message;
use dc_state::frecency::{Frecency, Kind, Usage};
use gpui::{Context, Window};

/// Settings-proto type 2, `FrecencyUserSettings`.
pub(super) const FRECENCY_KEY: &str = "settings-proto:2";

/// What module 121681 tracks for an account with no reaction history, in this order, all at once.
const DEFAULT_REACTIONS: [&str; 13] = [
    "100",
    "100",
    "thumbsup",
    "thumbsup",
    "thumbsdown",
    "thumbsdown",
    "heart",
    "point_up",
    "eyes",
    "weary",
    "laughing",
    "white_check_mark",
    "x",
];

/// One info line per outside effect of a menu row: what it does and how long the payload is, never the payload.
/// In an inert run the effect itself is then skipped and gpui notes that on its own `inert:` line.
pub(super) fn log_effect(row: &str, effect: &str, length: usize) {
    tracing::info!(row, effect, length, "menu action effect");
    #[cfg(feature = "capture")]
    if let Ok(mut lines) = EFFECTS.lock() {
        lines.push(format!("effect: {row}: {effect}, {length} bytes"));
    }
}

/// Harness: the effect lines of the row that just ran, for the script's answer.
#[cfg(feature = "capture")]
static EFFECTS: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

#[cfg(feature = "capture")]
pub(super) fn take_effects() -> Vec<String> {
    EFFECTS
        .lock()
        .map(|mut lines| std::mem::take(&mut *lines))
        .unwrap_or_default()
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or_default()
}

impl Root {
    pub(super) fn request_frecency(&mut self) {
        let _ = self.requests.send(crate::net::Request::Fetch {
            key: FRECENCY_KEY.to_owned(),
            route: "/users/@me/settings-proto/2".to_owned(),
        });
    }

    pub(super) fn reaction_frecency(&self) -> Frecency {
        let mut frecency = Frecency::new(Kind::Reaction);
        let stored = self
            .fetched
            .get(FRECENCY_KEY)
            .and_then(|body| body["settings"].as_str())
            .map(|settings| {
                dc_proto::frecency::emoji_map(settings, dc_proto::frecency::EMOJI_REACTION_FRECENCY)
            })
            .unwrap_or_default();
        let now = now_ms();
        if stored.is_empty() {
            for name in DEFAULT_REACTIONS {
                frecency.track(name, now);
            }
        } else {
            frecency.overwrite(
                stored
                    .into_iter()
                    .map(|(key, item)| {
                        (
                            key,
                            Usage {
                                total_uses: item.total_uses,
                                recent_uses: item.recent_uses,
                            },
                        )
                    })
                    .collect(),
            );
        }
        for (name, at) in &self.reactions_used {
            frecency.track(name, *at);
        }
        frecency
    }

    /// `ef.frequently`: reaction emoji names by frecency, with this session's reactions tracked on top.
    pub(super) fn frequent_reactions(&self) -> Vec<String> {
        // `lookupKey`: a unicode emoji by name, or a custom emoji this client knows.
        self.reaction_frecency().frequently(now_ms(), |key| {
            dc_tokens::emoji_by_name(key).is_some()
                || key
                    .parse::<u64>()
                    .is_ok_and(|id| self.stores.guilds.iter().any(|guild| guild.has_emoji(id)))
        })
    }

    pub(super) fn request_emoji_image(&mut self, surrogates: &str) {
        if let Some(file) = dc_tokens::emoji_file(surrogates) {
            let url = format!("{}/assets/{file}", dc_proto::pin::WEBAPP_ORIGIN);
            self.request_image(format!("emoji:{surrogates}"), url);
        }
    }

    /// Records a reaction for the frecency list (`track` on `ef`).
    pub(super) fn track_reaction(&mut self, key: &str) {
        let entry = dc_tokens::emoji_data::EMOJIS
            .iter()
            .find(|emoji| emoji.surrogates == key)
            .map(|emoji| emoji.names[0].to_owned())
            .or_else(|| key.parse::<u64>().ok().map(|_| key.to_owned()))
            .or_else(|| {
                super::menu::parse_reaction_route(key)
                    .1
                    .map(|id| id.to_string())
            });
        if let Some(entry) = entry {
            self.reactions_used.push((entry, now_ms()));
        }
    }

    /// Speak Message / Stop Speaking Message (`SPEAK_MESSAGE`, `STOP_SPEAKING`).
    fn speak_message(&mut self, message: Message, cx: &mut Context<Self>) {
        if self.speaking_message == Some(message.id) {
            self.speech.stop();
            self.speaking_message = None;
            cx.notify();
            return;
        }
        let users = &self.stores.users;
        let text = crate::speech::utterance(
            message.author.display_name(),
            &message.content,
            message
                .referenced
                .as_ref()
                .map(|referenced| referenced.author.display_name()),
            |id| {
                id.parse::<u64>()
                    .ok()
                    .and_then(|id| users.get(&id))
                    .map(|user| user.display_name().to_owned())
            },
        );
        self.speech.speak(text, self.speech_rate());
        self.speaking_message = Some(message.id);
        // Back to Speak Message once the voice falls silent.
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(300))
                    .await;
                let done = this
                    .update(cx, |this, cx| {
                        if this.speech.is_speaking() {
                            return false;
                        }
                        this.speaking_message = None;
                        cx.notify();
                        true
                    })
                    .unwrap_or(true);
                if done {
                    break;
                }
            }
        })
        .detach();
        cx.notify();
    }

    pub(super) fn run_message_action(
        &mut self,
        action: Action,
        message: Message,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match action {
            // Not in the pinned client: BypassPinPrompt (Equicord `src/equicordplugins/bypassPinPrompt`) pins and
            // unpins without the question (`confirmPin`/`confirmUnpin` become `pinMessage`/`unpinMessage`).
            Action::Pin if crate::plugin_on!("BypassPinPrompt") => {
                self.run_unconfirmed(Action::Pin, message.id, cx)
            }
            Action::Pin if message.pinned => self.confirm_unpin = Some(message),
            Action::Pin => self.confirm_pin = Some(message),
            Action::MarkUnread => self.mark_unread(message.channel_id, message.id),
            Action::Bookmark => self.toggle_bookmark(message.channel_id, message.id, cx),
            Action::Speak => self.speak_message(message, cx),
            Action::EndPoll => self.poll_end_ask(message.channel_id, message.id),
            Action::Report => self.open_report_message(&message, false, window, cx),
            Action::CopySelection => {
                let text = self.menu_extra.selection.clone();
                log_effect("Copy", "clipboard text", text.len());
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
            }
            // Module 826308: the text goes into a Google search in the browser (or ReplaceGoogleSearch target engine).
            Action::SearchGoogle => {
                let url = super::plugin_hooks::replace_google_search::direct_search_url(
                    &self.menu_extra.selection,
                );
                log_effect("Search with Google", "open browser", url.len());
                cx.open_url(&url);
            }
            Action::CopyUrl => {
                if let Some(url) = self.menu_url() {
                    log_effect("Copy Link", "clipboard text", url.len());
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(url));
                    self.show_success_toast("Link Copied!".into(), cx);
                }
            }
            // `^(tel|sms|mailto):([^?;]+)`: what follows the scheme, up to a query or a parameter.
            Action::CopyContact => {
                if let Some(url) = self.menu_url()
                    && let Some((_, rest)) = url.split_once(':')
                {
                    let address = rest.split(['?', ';']).next().unwrap_or(rest).to_owned();
                    log_effect("Copy Contact", "clipboard text", address.len());
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(address));
                    self.show_success_toast("Link Copied!".into(), cx);
                }
            }
            Action::SendSms => {
                if let Some(url) = self.menu_url() {
                    self.follow_link(&url.replacen("tel:", "sms:", 1), &url, cx);
                }
            }
            Action::OpenUrl => {
                if let Some(url) = self.menu_url() {
                    log_effect("Open Link", "follow link", url.len());
                    let label = match &self.menu_extra.hit {
                        Some(super::menu::Hit::Link { label, .. }) => label.clone(),
                        _ => String::new(),
                    };
                    self.follow_link(&url, &label, cx);
                }
            }
            Action::FavoriteEmoji => {
                if let Some(super::menu::Hit::Emoji { key }) = self.menu_extra.hit.clone() {
                    self.toggle_favorite_emoji(&key);
                }
            }
            Action::FavoriteSticker => {
                if let Some(super::menu::Hit::Sticker { id }) = self.menu_extra.hit.clone() {
                    self.toggle_favorite_sticker(id, cx);
                }
            }
            Action::VideoStats => {
                self.toggle_menu_video_stats();
                cx.notify();
            }
            Action::CopyImage => {
                if let Some(image) = self.menu_image() {
                    let (key, url) = self.menu_media_source();
                    if !image.bytes().is_empty() {
                        log_effect("Copy Image", "clipboard image", image.bytes().len());
                    }
                    self.copy_picture_with_source(key, url, image, cx);
                } else {
                    self.show_app_toast("Unable to copy image", cx);
                }
            }
            Action::SaveImage => self.save_menu_image(cx),
            Action::MarkNotSensitive => {
                let hit_url = self.menu_url();
                let mut attachment_ids: Vec<dc_state::Id> = message
                    .attachments
                    .iter()
                    .filter(|att| {
                        let flagged =
                            att.flags & super::media_image::ATTACHMENT_HARM_FLAGS_ALL != 0;
                        flagged
                            && hit_url
                                .as_deref()
                                .is_none_or(|url| att.url == url || att.proxy_url == url)
                    })
                    .map(|att| att.id)
                    .collect();
                if attachment_ids.is_empty() {
                    attachment_ids = message
                        .attachments
                        .iter()
                        .filter(|att| {
                            att.flags & super::media_image::ATTACHMENT_HARM_FLAGS_ALL != 0
                        })
                        .map(|att| att.id)
                        .collect();
                }
                self.open_sensitive_media_modal(
                    message.channel_id,
                    message.id,
                    attachment_ids,
                    Vec::new(),
                    cx,
                );
            }
            Action::SaveVoiceFile => {
                if let Some(attachment) = message.attachments.first() {
                    self.download_attachment(attachment, cx);
                }
            }
            Action::Forward => self.open_forward(message, window, cx),
            Action::Thread => self.open_new_thread_from(message, window, cx),
            Action::ViewReactions => self.open_view_reactions(message, cx),
            Action::AddReaction => {
                if let Some(super::menu::OpenMenu { anchor, .. }) = self.last_menu {
                    let at = match anchor {
                        super::menu::Anchor::Pointer(at) | super::menu::Anchor::MoreButton(at) => {
                            at
                        }
                    };
                    self.open_picker(
                        super::picker::Target::Reaction {
                            channel: message.channel_id,
                            message: message.id,
                        },
                        at,
                        window,
                        cx,
                    );
                }
            }
            _ => {
                let _ = (window, cx);
            }
        }
    }

    /// The address of what the open menu was opened on.
    fn menu_url(&self) -> Option<String> {
        match self.menu_extra.hit.as_ref()? {
            super::menu::Hit::Link { url, .. }
            | super::menu::Hit::Media { url, .. }
            | super::menu::Hit::Video { url, .. } => Some(url.clone()),
            super::menu::Hit::Emoji { .. } | super::menu::Hit::Sticker { .. } => None,
        }
    }

    fn finish_copy_decoded(
        &mut self,
        decoded: Option<image::RgbaImage>,
        cx: &mut Context<Self>,
    ) {
        #[cfg(windows)]
        let written = decoded
            .ok_or("the picture could not be decoded")
            .and_then(|picture| crate::clipboard_image::write(&picture));
        // Elsewhere gpui's clipboard offers the picture as `image/png`, the type X11 and Wayland programs read.
        #[cfg(not(windows))]
        let written = decoded
            .ok_or("the picture could not be decoded")
            .and_then(|picture| {
                crate::clipboard_image::png(&picture).ok_or("PNG encoding failed")
            })
            .map(|png| {
                if !crate::inert::on() {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_image(
                        &gpui::Image::from_bytes(gpui::ImageFormat::Png, png),
                    ));
                }
            });
        match written {
            Ok(()) => self.show_success_toast("Image Copied!".into(), cx),
            Err(reason) => {
                tracing::warn!(reason, "copy image failed");
                self.show_app_toast("Unable to copy image", cx);
            }
        }
    }

    /// Module 115184 `copyImage`: the picture goes on the clipboard as a bitmap and as PNG (`clipboard_image`), then
    /// "Image Copied!" or, when it cannot be decoded or the clipboard refuses it, "Unable to copy image".
    pub(super) fn copy_picture(
        &mut self,
        picture: std::sync::Arc<gpui::Image>,
        cx: &mut Context<Self>,
    ) {
        if picture.bytes().is_empty() {
            self.show_app_toast("Unable to copy image", cx);
            return;
        }
        let decode = cx
            .background_executor()
            .spawn(async move { crate::clipboard_image::decode(picture.bytes()) });
        cx.spawn(async move |this, cx| {
            let decoded = decode.await;
            let _ = this.update(cx, |this, cx| this.finish_copy_decoded(decoded, cx));
        })
        .detach();
    }

    /// Like [`Self::copy_picture`], transparently reloading bytes from disk cache when `picture` was thinned
    /// while on screen, and triggering a background refetch if the disk entry is gone.
    pub(super) fn copy_picture_with_source(
        &mut self,
        key: Option<String>,
        url: Option<String>,
        picture: std::sync::Arc<gpui::Image>,
        cx: &mut Context<Self>,
    ) {
        if !picture.bytes().is_empty() {
            self.copy_picture(picture, cx);
            return;
        }
        let Some(source) = self.resolve_image_source(key.as_deref(), url) else {
            self.show_app_toast("Unable to copy image", cx);
            return;
        };
        let is_shop = key.as_deref().is_some_and(|k| k.starts_with("shop:img:"));
        let source_bg = source.clone();
        let decode = cx.background_executor().spawn(async move {
            let cached = read_cached_image_bytes(&source_bg, is_shop)?;
            let len = cached.len();
            crate::clipboard_image::decode(&cached).map(|decoded| (decoded, len))
        });
        cx.spawn(async move |this, cx| {
            let result = decode.await;
            let _ = this.update(cx, |this, cx| match result {
                Some((decoded, len)) => {
                    log_effect("Copy Image", "clipboard image", len);
                    this.finish_copy_decoded(Some(decoded), cx);
                }
                None => {
                    if let Some(key) = key {
                        this.refetch_image_key(key, source);
                    }
                    this.show_app_toast("Unable to copy image", cx);
                }
            });
        })
        .detach();
    }

    fn menu_image(&self) -> Option<std::sync::Arc<gpui::Image>> {
        match self.menu_extra.hit.as_ref()? {
            super::menu::Hit::Media { key, .. } => self.images.get(key).cloned(),
            super::menu::Hit::Link { .. }
            | super::menu::Hit::Video { .. }
            | super::menu::Hit::Emoji { .. }
            | super::menu::Hit::Sticker { .. } => None,
        }
    }

    fn menu_media_source(&self) -> (Option<String>, Option<String>) {
        match self.menu_extra.hit.as_ref() {
            Some(super::menu::Hit::Media { key, url }) => (Some(key.clone()), Some(url.clone())),
            _ => (None, None),
        }
    }

    fn resolve_image_source(&self, key: Option<&str>, url: Option<String>) -> Option<String> {
        key.and_then(|k| self.images.remembered_url(k))
            .map(str::to_owned)
            .or(url)
            .filter(|source| !source.is_empty())
    }

    /// Asks for a thinned image's encoded bytes again so a later copy/save has them.
    fn refetch_image_key(&mut self, key: String, source: String) {
        if !source.is_empty() && !self.images.retries.is_tracked(&key) {
            self.images.retries.sent(&key, &source);
            let _ = self
                .requests
                .send(crate::net::Request::Image { key, url: source });
        }
    }

    /// Module 115184 `saveImage`: a save dialog named after the file, then the picture's bytes go there.
    fn save_menu_image(&mut self, cx: &mut Context<Self>) {
        let (Some(image), Some(url)) = (self.menu_image(), self.menu_url()) else {
            return;
        };
        let (key, _) = self.menu_media_source();
        self.save_picture_with_source(key, &url, image, cx);
    }

    /// Module 115184 / 177079 `saveImage`: saves an already-cached image to disk via the native save dialog.
    pub(super) fn save_picture(
        &mut self,
        image: std::sync::Arc<gpui::Image>,
        url: &str,
        cx: &mut Context<Self>,
    ) {
        if image.bytes().is_empty() {
            self.show_app_toast("Unable to save image", cx);
            return;
        }
        let name = image_save_name(url);
        log_effect(
            "Save Image",
            "save dialog then file write",
            image.bytes().len(),
        );
        self.save_bytes_as(
            image.bytes().to_vec(),
            &name,
            super::save_as::SaveKind::Image,
            cx,
        );
    }

    /// Like [`Self::save_picture`], transparently reloading bytes from disk cache when `image` was thinned
    /// while on screen, and triggering a background refetch if the disk entry is gone.
    pub(super) fn save_picture_with_source(
        &mut self,
        key: Option<String>,
        url: &str,
        image: std::sync::Arc<gpui::Image>,
        cx: &mut Context<Self>,
    ) {
        if !image.bytes().is_empty() {
            self.save_picture(image, url, cx);
            return;
        }
        let Some(source) = self.resolve_image_source(key.as_deref(), Some(url.to_owned())) else {
            self.show_app_toast("Unable to save image", cx);
            return;
        };
        let is_shop = key.as_deref().is_some_and(|k| k.starts_with("shop:img:"));
        let name = image_save_name(url);
        let source_bg = source.clone();
        let read = cx
            .background_executor()
            .spawn(async move { read_cached_image_bytes(&source_bg, is_shop) });
        cx.spawn(async move |this, cx| {
            let bytes = read.await;
            let _ = this.update(cx, |this, cx| match bytes {
                Some(bytes) => {
                    log_effect("Save Image", "save dialog then file write", bytes.len());
                    this.save_bytes_as(bytes, &name, super::save_as::SaveKind::Image, cx);
                }
                None => {
                    if let Some(key) = key {
                        this.refetch_image_key(key, source);
                    }
                    this.show_app_toast("Unable to save image", cx);
                }
            });
        })
        .detach();
    }
}

fn image_save_name(url: &str) -> String {
    url.split(['?', '#'])
        .next()
        .and_then(|path| path.rsplit('/').next())
        .filter(|name| !name.is_empty())
        .unwrap_or("image.png")
        .to_owned()
}

fn read_cached_image_bytes(url: &str, is_shop: bool) -> Option<Vec<u8>> {
    let cached = if is_shop {
        super::shop::art_cache::read(url, None)
            .or_else(|| super::shop::art_cache::read_raw(url))
    } else {
        super::shop::art_cache::read_raw(url)
    }?;
    (!cached.bytes.is_empty()).then_some(cached.bytes)
}
