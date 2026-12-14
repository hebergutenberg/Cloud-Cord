//! FavoriteAnything UI hooks (`Equicord/src/equicordplugins/favoriteAnything`):
//! star button overlay on message attachments/files and the "Files" tab inside the expression picker.

use super::super::{Root, color, editor_style};
use super::action_chip;
use crate::editor::Editor;
use crate::net::{Request, Upload};
use crate::plugins::favorite_anything::{
    FA_PREFIX, FavoriteFile, decode_fa_token, encode_fa_token, is_favorited, list_favorites,
    toggle_favorite, upsert_favorite,
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use dc_state::Attachment;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, AppContext as _, Context, Entity, Focusable, FontWeight, InteractiveElement,
    IntoElement, ParentElement, SharedString, StatefulInteractiveElement, Styled, Window, div, img,
    list, px, svg,
};
use serde_json::Value;
use std::cell::RefCell;

pub(crate) const ID: &str = "FavoriteAnything";
const SEND_KEY_PREFIX: &str = "favorite-anything:send:";

thread_local! {
    static PICKER_SEARCH: RefCell<Option<Entity<Editor>>> = const { RefCell::new(None) };
    static PENDING_SENDS: RefCell<std::collections::HashMap<String, (u64, String, bool)>> =
        RefCell::new(std::collections::HashMap::new());
}

pub(in crate::ui) fn on() -> bool {
    !crate::plugins::bypassed() && crate::plugins::with(|s| s.is_on(ID))
}

fn flag(key: &str) -> bool {
    on() && crate::plugins::with(|s| s.value(ID, key) == Value::Bool(true))
}

pub(in crate::ui) fn local_thumbnails() -> bool {
    flag("localThumbnails")
}

#[cfg(feature = "capture")]
pub(in crate::ui) fn editors() -> Vec<Entity<Editor>> {
    PICKER_SEARCH.with(|slot| slot.borrow().iter().cloned().collect())
}

pub(in crate::ui) fn from_attachment(attachment: &Attachment) -> FavoriteFile {
    let proxy = if attachment.proxy_url.is_empty() {
        attachment.url.clone()
    } else {
        attachment.proxy_url.clone()
    };
    FavoriteFile {
        id: attachment.id.to_string(),
        filename: attachment.filename.clone(),
        size: attachment.size,
        url: attachment.url.clone(),
        proxy_url: proxy,
        content_type: attachment.content_type.clone().unwrap_or_default(),
        title: attachment.title.clone(),
        description: attachment.description.clone(),
        width: attachment.width.unwrap_or(160).max(1),
        height: attachment.height.unwrap_or(160).max(1),
    }
}

pub(in crate::ui) fn from_url(url: &str, name: Option<&str>) -> FavoriteFile {
    let filename = name
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned)
        .or_else(|| {
            url.rsplit('/')
                .next()
                .and_then(|s| s.split('?').next())
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        })
        .unwrap_or_else(|| "file".to_owned());
    FavoriteFile {
        id: "0".to_owned(),
        filename,
        size: 0,
        url: url.to_owned(),
        proxy_url: url.to_owned(),
        content_type: String::new(),
        title: name.map(str::to_owned),
        description: None,
        width: 160,
        height: 160,
    }
}

fn cache_upload_file(filename: &str, bytes: &[u8]) -> Option<std::path::PathBuf> {
    let dir = crate::storage::data_dir()?
        .join("cache")
        .join("favorite_anything");
    let _ = std::fs::create_dir_all(&dir);
    let safe_name: String = filename
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let ts = chrono::Utc::now().timestamp_millis();
    let path = dir.join(format!("{ts}-{safe_name}"));
    std::fs::write(&path, bytes).ok()?;
    Some(path)
}

impl Root {
    /// Star button shown over a message attachment or file card when FavoriteAnything is enabled.
    pub(in crate::ui) fn favorite_anything_star(
        &self,
        elem_id: String,
        group: SharedString,
        attachment: &Attachment,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !on() {
            return None;
        }
        let favored = is_favorited(&attachment.url);
        let item = from_attachment(attachment);
        Some(
            div()
                .id(SharedString::from(elem_id))
                .absolute()
                .top(px(6.))
                .left(px(6.))
                .size(px(28.))
                .rounded(px(6.))
                .bg(color("--background-surface-higher"))
                .border_1()
                .border_color(color("--border-subtle"))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .opacity(if favored { 1. } else { 0. })
                .group_hover(group, |style| style.opacity(1.))
                .hover(|style| style.opacity(1.).bg(color("--background-mod-normal")))
                .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    let _ = toggle_favorite(item.clone());
                    this.refresh_open_picker(cx);
                    cx.notify();
                }))
                .child(
                    svg()
                        .path(if favored {
                            "icons/gif_favorite_filled.svg"
                        } else {
                            "icons/gif_favorite.svg"
                        })
                        .size(px(16.))
                        .text_color(if favored {
                            color("--brand-500")
                        } else {
                            color("--interactive-text-default")
                        }),
                )
                .into_any_element(),
        )
    }

    pub(in crate::ui) fn favorite_anything_toggle_url(&mut self, url: &str, name: Option<&str>) {
        if on() {
            let _ = toggle_favorite(from_url(url, name));
        }
    }

    pub(in crate::ui) fn favorite_anything_ensure_images(&mut self) {
        if !on() {
            return;
        }
        if let Some(settings_str) = self
            .fetched
            .get(super::super::actions::FRECENCY_KEY)
            .and_then(|body| body["settings"].as_str())
        {
            for gif in dc_proto::frecency::favorite_gifs(settings_str) {
                if gif.url.starts_with(FA_PREFIX)
                    && let Some(decoded) = decode_fa_token(&gif.url)
                {
                    upsert_favorite(decoded);
                }
            }
        }
        for item in list_favorites() {
            if item.is_image() {
                let src = if item.proxy_url.is_empty() {
                    item.url.clone()
                } else {
                    item.proxy_url.clone()
                };
                self.request_image(format!("fa-thumb:{}", item.canonical_key()), src);
            }
        }
    }

    pub(in crate::ui) fn favorite_anything_files_panel(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let search_entity = PICKER_SEARCH.with(|slot| {
            let mut borrow = slot.borrow_mut();
            if let Some(existing) = borrow.as_ref() {
                return existing.clone();
            }
            let ed = cx.new(|cx| {
                let mut editor = Editor::new(editor_style(), cx);
                editor.set_single_line(true);
                editor.set_placeholder("Search Favorite Files".to_owned());
                editor
            });
            *borrow = Some(ed.clone());
            ed
        });
        let query = search_entity.read(cx).text().to_owned();
        let use_local_thumbs = local_thumbnails();
        let all_items = list_favorites();
        let items: Vec<FavoriteFile> = all_items
            .into_iter()
            .filter(|item| item.matches_query(&query))
            .collect();
        let focused = search_entity.read(cx).focus_handle(cx).is_focused(window);
        let row_count = items.len();
        let rows_list = list(
            gpui::ListState::new(row_count, gpui::ListAlignment::Top, px(80.)),
            cx.processor(move |this, idx: usize, _, cx| {
                let Some(item) = items.get(idx).cloned() else {
                    return div().into_any_element();
                };
                let thumb = if item.is_image() {
                    this.images
                        .get(&format!("fa-thumb:{}", item.canonical_key()))
                        .cloned()
                } else {
                    None
                };
                let url_for_remove = item.url.clone();
                let copy_value = encode_fa_token(&item).unwrap_or_else(|| item.url.clone());
                let click_item = item.clone();
                let show_thumb = item.is_image() || (use_local_thumbs && item.is_video());
                let kind_badge = if item.is_video() {
                    "VIDEO"
                } else if item.is_image() {
                    "IMAGE"
                } else {
                    "FILE"
                };
                div()
                    .id(SharedString::from(format!("fa-picker-row-{idx}")))
                    .h(px(64.))
                    .px(px(12.))
                    .py(px(6.))
                    .border_b_1()
                    .border_color(color("--border-subtle"))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .cursor_pointer()
                    .hover(|style| style.bg(color("--background-mod-subtle")))
                    .on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
                        this.favorite_anything_activate(&click_item, event.modifiers().shift, cx);
                    }))
                    .child(
                        div()
                            .size(px(48.))
                            .rounded(px(6.))
                            .bg(color("--background-base-low"))
                            .overflow_hidden()
                            .flex()
                            .items_center()
                            .justify_center()
                            .children(thumb.map(|pic| img(pic).size(px(48.))))
                            .when(item.is_image() || !show_thumb, |this| {
                                this.when(!item.is_image(), |d| {
                                    d.text_size(px(10.))
                                        .font_weight(FontWeight(700.))
                                        .text_color(color("--text-muted"))
                                        .child(kind_badge)
                                })
                            })
                            .when(show_thumb && !item.is_image(), |d| {
                                d.text_size(px(10.))
                                    .font_weight(FontWeight(700.))
                                    .text_color(color("--brand-500"))
                                    .child(kind_badge)
                            }),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(13.))
                                    .font_weight(FontWeight(600.))
                                    .text_color(color("--text-strong"))
                                    .child(item.display_label().to_owned()),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(11.))
                                    .text_color(color("--text-muted"))
                                    .child(format!(
                                        "{} ({})",
                                        super::super::components::humanize_filesize(item.size),
                                        item.filename
                                    )),
                            ),
                    )
                    .child(
                        action_chip(
                            SharedString::from(format!("fa-copy-{idx}")),
                            "Copy",
                            false,
                            false,
                        )
                        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(move |_, _, cx| {
                            cx.stop_propagation();
                            cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                                copy_value.clone(),
                            ));
                        }),
                    )
                    .child(
                        action_chip(
                            SharedString::from(format!("fa-remove-{idx}")),
                            "Remove",
                            false,
                            false,
                        )
                        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.stop_propagation();
                            crate::plugins::favorite_anything::remove_favorite(&url_for_remove);
                            cx.notify();
                        })),
                    )
                    .into_any_element()
            }),
        )
        .size_full();

        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.))
            .child(
                div().h(px(53.)).px(px(16.)).pb(px(12.)).flex().child(
                    div()
                        .w_full()
                        .h(px(40.))
                        .rounded(px(8.))
                        .border_1()
                        .border_color(if focused {
                            color("--input-border-active")
                        } else {
                            color("--input-border-default")
                        })
                        .bg(color("--input-background-default"))
                        .px(px(10.))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            svg()
                                .path("icons/picker_search.svg")
                                .size(px(16.))
                                .text_color(color("--input-text-default")),
                        )
                        .child(div().flex_1().min_w(px(0.)).child(search_entity)),
                ),
            )
            .child(
                div()
                    .flex_1()
                    .min_h(px(0.))
                    .px(px(8.))
                    .children(if row_count == 0 {
                        Some(
                            div()
                                .size_full()
                                .flex()
                                .flex_col()
                                .items_center()
                                .justify_center()
                                .gap(px(6.))
                                .text_color(color("--text-muted"))
                                .text_size(px(13.))
                                .child("No favorited files yet.")
                                .child("Click the star on any message file or attachment.")
                                .into_any_element(),
                        )
                    } else {
                        None
                    })
                    .when(row_count > 0, |this| this.child(rows_list)),
            )
            .into_any_element()
    }

    fn favorite_anything_activate(
        &mut self,
        item: &FavoriteFile,
        shift_insert_link: bool,
        cx: &mut Context<Self>,
    ) {
        if shift_insert_link {
            let link = format!("{} ", item.url);
            self.composer
                .update(cx, |editor, cx| editor.insert(&link, cx));
            self.picker = None;
            cx.notify();
            return;
        }
        let Some(channel) = self.channel else {
            return;
        };
        let attach_to_composer =
            !self.composer.read(cx).text().trim().is_empty() || !self.pending_files.is_empty();
        let req_id = format!(
            "{SEND_KEY_PREFIX}{}",
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)
        );
        PENDING_SENDS.with(|slot| {
            slot.borrow_mut().insert(
                req_id.clone(),
                (channel, item.filename.clone(), attach_to_composer),
            );
        });
        let _ = self.requests.send(Request::PluginFetchBytes {
            key: req_id,
            url: item.url.clone(),
        });
        self.picker = None;
        cx.notify();
    }

    pub(in crate::ui) fn favorite_anything_fetched(
        &mut self,
        key: &str,
        body: &Value,
        cx: &mut Context<Self>,
    ) -> bool {
        if !key.starts_with(SEND_KEY_PREFIX) {
            return false;
        }
        let Some((channel, filename, attach_to_composer)) =
            PENDING_SENDS.with(|slot| slot.borrow_mut().remove(key))
        else {
            return true;
        };
        if body["ok"] == true
            && let Some(b64) = body["b64"].as_str()
            && let Ok(bytes) = STANDARD.decode(b64)
            && let Some(path) = cache_upload_file(&filename, &bytes)
        {
            if attach_to_composer {
                self.attach_files(vec![path], cx);
            } else {
                let ping = self.reply_ping;
                let reply = self
                    .replying
                    .take()
                    .map(|message| (self.guild, message.id, ping));
                self.start_local_send(
                    channel,
                    String::new(),
                    vec![Upload {
                        path,
                        name: filename,
                        description: None,
                        is_clip: false,
                        clip: None,
                    }],
                    reply,
                    Vec::new(),
                );
            }
            cx.notify();
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_state_keeps_local_thumbnails_disabled() {
        assert!(!local_thumbnails());
    }
}
