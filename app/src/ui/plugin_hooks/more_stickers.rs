//! MoreStickers UI hooks (`Equicord/src/equicordplugins/moreStickers.desktop`):
//! LINE Sticker Store & Custom Pack manager in plugin settings, "Stickers+" tab in the
//! expression picker, and sticker upload / direct send / link insert.

use super::super::{Root, color, editor_style};
use super::action_chip;
use crate::editor::Editor;
use crate::net::{Request, Upload};
use crate::plugins::more_stickers::{
    MoreSticker, build_custom_pack, delete_pack, line_store_url, list_packs, parse_line_pack_html,
    parse_line_pack_id, save_pack,
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, AppContext as _, Context, Entity, Focusable, FontWeight, InteractiveElement,
    IntoElement, ListAlignment, ListState, ParentElement, SharedString, StatefulInteractiveElement,
    Styled, Window, div, img, list, px, svg,
};
use serde_json::Value;
use std::cell::RefCell;

pub(crate) const ID: &str = "MoreStickers";
const LINE_FETCH_PREFIX: &str = "more-stickers:line:";
const SEND_KEY_PREFIX: &str = "more-stickers:send:";

thread_local! {
    static SEARCH_EDITOR: RefCell<Option<Entity<Editor>>> = const { RefCell::new(None) };
    static LINE_URL_EDITOR: RefCell<Option<Entity<Editor>>> = const { RefCell::new(None) };
    static CUSTOM_TITLE_EDITOR: RefCell<Option<Entity<Editor>>> = const { RefCell::new(None) };
    static CUSTOM_URLS_EDITOR: RefCell<Option<Entity<Editor>>> = const { RefCell::new(None) };
    static SELECTED_PACK_ID: RefCell<Option<String>> = const { RefCell::new(None) };
    static STATUS_MSG: RefCell<Option<String>> = const { RefCell::new(None) };
    static PENDING_LINE: RefCell<std::collections::HashMap<String, String>> =
        RefCell::new(std::collections::HashMap::new());
    static PENDING_SENDS: RefCell<std::collections::HashMap<String, (u64, String, bool)>> =
        RefCell::new(std::collections::HashMap::new());
}

pub(in crate::ui) fn on() -> bool {
    !crate::plugins::bypassed() && crate::plugins::with(|s| s.is_on(ID))
}

fn flag(key: &str) -> bool {
    on() && crate::plugins::with(|s| s.value(ID, key) == Value::Bool(true))
}

pub(in crate::ui) fn prompt_to_upload() -> bool {
    flag("promptToUpload")
}

#[cfg(feature = "capture")]
pub(in crate::ui) fn editors() -> Vec<Entity<Editor>> {
    let mut out = Vec::new();
    for slot in [
        &SEARCH_EDITOR,
        &LINE_URL_EDITOR,
        &CUSTOM_TITLE_EDITOR,
        &CUSTOM_URLS_EDITOR,
    ] {
        slot.with(|cell| out.extend(cell.borrow().iter().cloned()));
    }
    out
}

fn cache_sticker_upload(filename: &str, bytes: &[u8]) -> Option<std::path::PathBuf> {
    let dir = crate::storage::data_dir()?
        .join("cache")
        .join("more_stickers");
    let _ = std::fs::create_dir_all(&dir);
    let safe: String = filename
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
    let path = dir.join(format!("{ts}-{safe}"));
    std::fs::write(&path, bytes).ok()?;
    Some(path)
}

fn single_line_editor(
    slot: &'static std::thread::LocalKey<RefCell<Option<Entity<Editor>>>>,
    placeholder: &str,
    cx: &mut Context<Root>,
) -> Entity<Editor> {
    slot.with(|cell| {
        let mut borrow = cell.borrow_mut();
        if let Some(existing) = borrow.as_ref() {
            return existing.clone();
        }
        let ed = cx.new(|cx| {
            let mut editor = Editor::new(editor_style(), cx);
            editor.set_single_line(true);
            editor.set_placeholder(placeholder.to_owned());
            editor
        });
        *borrow = Some(ed.clone());
        ed
    })
}

impl Root {
    /// Custom settings card section for managing LINE Store and custom sticker packs.
    pub(in crate::ui) fn more_stickers_settings(&self, cx: &mut Context<Self>) -> AnyElement {
        let line_editor = single_line_editor(
            &LINE_URL_EDITOR,
            "https://store.line.me/stickershop/product/29577/en or Pack ID",
            cx,
        );
        let title_editor = single_line_editor(&CUSTOM_TITLE_EDITOR, "Custom Pack Title", cx);
        let urls_editor =
            single_line_editor(&CUSTOM_URLS_EDITOR, "Image URLs separated by commas", cx);
        let packs = list_packs();
        let status = STATUS_MSG.with(|s| s.borrow().clone());

        div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(
                div()
                    .text_size(px(12.))
                    .font_weight(FontWeight(700.))
                    .text_color(color("--text-strong"))
                    .child("Sticker Packs"),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex_1()
                            .h(px(34.))
                            .rounded(px(6.))
                            .border_1()
                            .border_color(color("--input-border-default"))
                            .bg(color("--input-background-default"))
                            .px(px(8.))
                            .flex()
                            .items_center()
                            .child(line_editor.clone()),
                    )
                    .child(
                        action_chip("more-stickers-add-line", "Add LINE Pack", true, false)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let raw = line_editor.read(cx).text().to_owned();
                                if let Some(pack_id) = parse_line_pack_id(&raw) {
                                    let url = line_store_url(&pack_id);
                                    let key = format!("{LINE_FETCH_PREFIX}{pack_id}");
                                    PENDING_LINE.with(|p| {
                                        p.borrow_mut().insert(key.clone(), pack_id.clone());
                                    });
                                    STATUS_MSG.with(|s| {
                                        *s.borrow_mut() =
                                            Some(format!("Fetching LINE pack {pack_id}..."));
                                    });
                                    let _ = this
                                        .requests
                                        .send(Request::PluginLineStickerFetch { key, url });
                                } else {
                                    STATUS_MSG.with(|s| {
                                        *s.borrow_mut() = Some(
                                            "Enter a valid LINE Store sticker URL or ID.".into(),
                                        );
                                    });
                                }
                                cx.notify();
                            })),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .w(px(150.))
                            .h(px(34.))
                            .rounded(px(6.))
                            .border_1()
                            .border_color(color("--input-border-default"))
                            .bg(color("--input-background-default"))
                            .px(px(8.))
                            .flex()
                            .items_center()
                            .child(title_editor.clone()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .h(px(34.))
                            .rounded(px(6.))
                            .border_1()
                            .border_color(color("--input-border-default"))
                            .bg(color("--input-background-default"))
                            .px(px(8.))
                            .flex()
                            .items_center()
                            .child(urls_editor.clone()),
                    )
                    .child(
                        action_chip("more-stickers-add-custom", "Add Custom Pack", false, false)
                            .on_click(cx.listener(move |_, _, _, cx| {
                                let title = title_editor.read(cx).text().to_owned();
                                let urls = urls_editor.read(cx).text().to_owned();
                                if let Some(pack) = build_custom_pack(&title, &urls) {
                                    let name = pack.title.clone();
                                    save_pack(pack);
                                    title_editor.update(cx, |ed, _| ed.set_text(""));
                                    urls_editor.update(cx, |ed, _| ed.set_text(""));
                                    STATUS_MSG.with(|s| {
                                        *s.borrow_mut() = Some(format!("Added pack \"{name}\"."));
                                    });
                                } else {
                                    STATUS_MSG.with(|s| {
                                        *s.borrow_mut() = Some(
                                            "Provide a title and at least one http(s) URL.".into(),
                                        );
                                    });
                                }
                                cx.notify();
                            })),
                    ),
            )
            .children(status.map(|msg| {
                div()
                    .text_size(px(12.))
                    .text_color(color("--text-muted"))
                    .child(msg)
            }))
            .children(packs.into_iter().enumerate().map(|(i, pack)| {
                let pack_id = pack.id.clone();
                div()
                    .px(px(10.))
                    .py(px(6.))
                    .rounded(px(6.))
                    .bg(color("--background-base-low"))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .truncate()
                            .text_size(px(12.))
                            .text_color(color("--text-default"))
                            .child(format!(
                                "{} — {} stickers (by {})",
                                pack.title,
                                pack.stickers.len(),
                                pack.author
                            )),
                    )
                    .child(
                        action_chip(
                            SharedString::from(format!("more-stickers-del-{i}")),
                            "Delete",
                            false,
                            false,
                        )
                        .on_click(cx.listener(move |_, _, _, cx| {
                            delete_pack(&pack_id);
                            cx.notify();
                        })),
                    )
            }))
            .into_any_element()
    }

    pub(in crate::ui) fn more_stickers_ensure_images(&mut self) {
        if !on() {
            return;
        }
        for pack in list_packs() {
            if !pack.logo_url.is_empty() {
                self.request_image(format!("ms-logo:{}", pack.id), pack.logo_url.clone());
            }
            for s in &pack.stickers {
                self.request_image(format!("ms-sticker:{}", s.id), s.image.clone());
            }
        }
    }

    /// The `Stickers+` tab panel inside the expression picker.
    pub(in crate::ui) fn more_stickers_panel(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let search_editor = single_line_editor(&SEARCH_EDITOR, "Search Stickers+", cx);
        let query = search_editor.read(cx).text().trim().to_ascii_lowercase();
        let packs = list_packs();
        let selected_id = SELECTED_PACK_ID.with(|cell| {
            let cur = cell.borrow().clone();
            cur.filter(|id| packs.iter().any(|p| &p.id == id))
                .or_else(|| packs.first().map(|p| p.id.clone()))
        });
        let visible_stickers: Vec<MoreSticker> = if query.is_empty() {
            packs
                .iter()
                .find(|p| Some(&p.id) == selected_id.as_ref())
                .map(|p| p.stickers.clone())
                .unwrap_or_default()
        } else {
            let mut out = Vec::new();
            for p in &packs {
                let pack_matches = p.title.to_ascii_lowercase().contains(&query);
                for s in &p.stickers {
                    if pack_matches || s.title.to_ascii_lowercase().contains(&query) {
                        out.push(s.clone());
                    }
                }
            }
            out
        };
        let row_count = visible_stickers.len().div_ceil(4);
        let focused = search_editor.read(cx).focus_handle(cx).is_focused(window);
        let rail = div()
            .id("ms-pack-rail")
            .w(px(48.))
            .h_full()
            .py(px(6.))
            .overflow_y_scroll()
            .bg(color("--background-base-lowest"))
            .flex()
            .flex_col()
            .items_center()
            .gap(px(6.))
            .children(packs.iter().enumerate().map(|(i, pack)| {
                let active = Some(&pack.id) == selected_id.as_ref();
                let pid = pack.id.clone();
                let logo = self.images.get(&format!("ms-logo:{}", pack.id)).cloned();
                div()
                    .id(SharedString::from(format!("ms-rail-{i}")))
                    .size(px(34.))
                    .rounded(px(8.))
                    .cursor_pointer()
                    .bg(if active {
                        color("--background-mod-normal")
                    } else {
                        color("--background-base-lowest")
                    })
                    .hover(|st| st.bg(color("--background-mod-subtle")))
                    .flex()
                    .items_center()
                    .justify_center()
                    .on_click(cx.listener(move |_, _, _, cx| {
                        SELECTED_PACK_ID.with(|cell| *cell.borrow_mut() = Some(pid.clone()));
                        cx.notify();
                    }))
                    .children(logo.map(|pic| img(pic).size(px(26.)).rounded(px(4.))))
                    .when(
                        self.images.get(&format!("ms-logo:{}", pack.id)).is_none(),
                        |d| {
                            d.text_size(px(11.))
                                .font_weight(FontWeight(700.))
                                .text_color(color("--text-default"))
                                .child(pack.title.chars().take(2).collect::<String>())
                        },
                    )
            }));

        let grid = list(
            ListState::new(row_count, ListAlignment::Top, px(96.)),
            cx.processor(move |this, row_ix: usize, _, cx| {
                let start = row_ix * 4;
                let end = (start + 4).min(visible_stickers.len());
                div()
                    .h(px(102.))
                    .px(px(10.))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .children((start..end).map(|idx| {
                        let st = visible_stickers[idx].clone();
                        let pic = this.images.get(&format!("ms-sticker:{}", st.id)).cloned();
                        let missing_pic = pic.is_none();
                        let label = st.title.clone();
                        div()
                            .id(SharedString::from(format!("ms-cell-{idx}")))
                            .size(px(94.))
                            .rounded(px(8.))
                            .cursor_pointer()
                            .hover(|s| s.bg(color("--background-mod-subtle")))
                            .flex()
                            .items_center()
                            .justify_center()
                            .on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
                                this.more_stickers_send(
                                    &st,
                                    event.modifiers().shift,
                                    event.modifiers().control || event.modifiers().platform,
                                    cx,
                                );
                            }))
                            .children(pic.map(|p| img(p).size(px(86.))))
                            .when(missing_pic, |d| {
                                d.text_size(px(11.))
                                    .text_color(color("--text-muted"))
                                    .child(label)
                            })
                    }))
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
                        .child(div().flex_1().min_w(px(0.)).child(search_editor)),
                ),
            )
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h(px(0.))
                    .child(rail)
                    .child(
                        div()
                            .flex_1()
                            .min_h(px(0.))
                            .when(packs.is_empty(), |d| {
                                d.flex()
                                    .flex_col()
                                    .items_center()
                                    .justify_center()
                                    .gap(px(6.))
                                    .text_size(px(13.))
                                    .text_color(color("--text-muted"))
                                    .child("No sticker packs added yet.")
                                    .child("Open MoreStickers plugin settings to add LINE or custom packs.")
                            })
                            .when(!packs.is_empty(), |d| d.child(grid)),
                    ),
            )
            .into_any_element()
    }

    fn more_stickers_send(
        &mut self,
        sticker: &MoreSticker,
        shift: bool,
        ctrl: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(channel) = self.channel else {
            return;
        };
        if shift {
            if ctrl {
                let text = format!("{} ", sticker.image);
                self.composer.update(cx, |ed, cx| ed.insert(&text, cx));
            } else {
                self.start_local_text(channel, sticker.image.clone());
            }
            self.picker = None;
            cx.notify();
            return;
        }
        let stage_in_composer = prompt_to_upload()
            || !self.composer.read(cx).text().trim().is_empty()
            || !self.pending_files.is_empty();
        let ext = if sticker.image.to_ascii_lowercase().contains(".gif") {
            "gif"
        } else if sticker.image.to_ascii_lowercase().contains(".webp") {
            "webp"
        } else {
            "png"
        };
        let filename = format!("{}.{ext}", sticker.title);
        let req_id = format!(
            "{SEND_KEY_PREFIX}{}",
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)
        );
        PENDING_SENDS.with(|slot| {
            slot.borrow_mut()
                .insert(req_id.clone(), (channel, filename, stage_in_composer));
        });
        let _ = self.requests.send(Request::PluginFetchBytes {
            key: req_id,
            url: sticker.image.clone(),
        });
        self.picker = None;
        cx.notify();
    }

    pub(in crate::ui) fn more_stickers_fetched(
        &mut self,
        key: &str,
        body: &Value,
        cx: &mut Context<Self>,
    ) -> bool {
        if let Some(pack_id) = PENDING_LINE.with(|p| p.borrow_mut().remove(key)) {
            if body["ok"] == true
                && let Some(html) = body["html"].as_str()
                && let Some(pack) = parse_line_pack_html(&pack_id, html)
            {
                let title = pack.title.clone();
                save_pack(pack);
                STATUS_MSG
                    .with(|s| *s.borrow_mut() = Some(format!("Imported LINE pack \"{title}\".")));
            } else {
                let err = body["error"]
                    .as_str()
                    .unwrap_or("Could not parse LINE sticker pack.");
                STATUS_MSG.with(|s| *s.borrow_mut() = Some(err.to_owned()));
            }
            cx.notify();
            return true;
        }
        if key.starts_with(SEND_KEY_PREFIX) {
            if let Some((channel, filename, stage_in_composer)) =
                PENDING_SENDS.with(|slot| slot.borrow_mut().remove(key))
                && body["ok"] == true
                && let Some(b64) = body["b64"].as_str()
                && let Ok(bytes) = STANDARD.decode(b64)
                && let Some(path) = cache_sticker_upload(&filename, &bytes)
            {
                if stage_in_composer {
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
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_state_keeps_prompt_to_upload_disabled() {
        assert!(!prompt_to_upload());
    }
}
