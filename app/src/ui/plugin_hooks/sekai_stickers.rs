//! SekaiStickers UI hooks (`Equicord/src/equicordplugins/sekaiStickers`):
//! adds a composer chat bar button and interactive modal with Project Sekai character presets,
//! outlined curved/straight text rendering, character picker, copy PNG, save PNG, and send to channel.

use super::super::native_dialog::{FileFilter, save_path};
use super::super::tooltip::{Side, Tip};
use super::super::{Root, color, editor_style};
use super::{action_chip, plugin_modal};
use crate::editor::{Editor, EditorEvent};
use crate::net::Request;
use crate::plugins::sekai_stickers::{
    CANVAS_H, CANVAS_W, ID, SS_FANG_TANG_TI_URL, StickerSpec, YURUKA_FONT_URL, character_image_url,
    default_spec, render_sticker_rgba_and_png,
};
use crate::plugins::sekai_stickers_data::CHARACTERS;
use base64::Engine as _;
use gpui::{
    AnyElement, AppContext as _, Context, Entity, FontWeight, InteractiveElement, IntoElement,
    ListAlignment, ListState, ParentElement, RenderImage, SharedString, StatefulInteractiveElement,
    Styled, div, img, list, px, svg,
};
use serde_json::Value;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

const FONT_FETCH_KEY: &str = "sekai-stickers:fonts";
const IMG_FETCH_PREFIX: &str = "sekai-stickers:img:";

static PNG_FILTERS: &[FileFilter] = &[FileFilter {
    name: "PNG Image",
    spec: "*.png",
}];

struct SekaiUiState {
    open: bool,
    picker_open: bool,
    spec: StickerSpec,
    preview_image: Option<Arc<RenderImage>>,
    last_png: Option<Vec<u8>>,
    fonts: Vec<Vec<u8>>,
    fonts_requested: bool,
    base_images: HashMap<String, Vec<u8>>,
    in_flight_images: HashSet<String>,
    dirty_preview: bool,
    char_search: String,
    picker_list: ListState,
}

impl Default for SekaiUiState {
    fn default() -> Self {
        Self {
            open: false,
            picker_open: false,
            spec: default_spec(),
            preview_image: None,
            last_png: None,
            fonts: Vec::new(),
            fonts_requested: false,
            base_images: HashMap::new(),
            in_flight_images: HashSet::new(),
            dirty_preview: true,
            char_search: String::new(),
            picker_list: ListState::new(0, ListAlignment::Top, px(240.)),
        }
    }
}

thread_local! {
    static STATE: RefCell<SekaiUiState> = RefCell::new(SekaiUiState::default());
    static TEXT_EDITOR: RefCell<Option<Entity<Editor>>> = const { RefCell::new(None) };
    static SEARCH_EDITOR: RefCell<Option<Entity<Editor>>> = const { RefCell::new(None) };
}

pub(in crate::ui) fn on() -> bool {
    !crate::plugins::bypassed() && crate::plugins::with(|s| s.is_on(ID))
}

pub(in crate::ui) fn auto_close_modal() -> bool {
    crate::plugins::with(|s| s.value(ID, "AutoCloseModal") != Value::Bool(false))
}

#[cfg(feature = "capture")]
pub(in crate::ui) fn editors() -> Vec<Entity<Editor>> {
    let mut out = Vec::new();
    for slot in [&TEXT_EDITOR, &SEARCH_EDITOR] {
        slot.with(|c| out.extend(c.borrow().iter().cloned()));
    }
    out
}

fn ensure_text_editor(initial: &str, cx: &mut Context<Root>) -> Entity<Editor> {
    TEXT_EDITOR.with(|cell| {
        cell.borrow_mut()
            .get_or_insert_with(|| {
                let initial_s = initial.to_owned();
                let ed = cx.new(|cx| {
                    let mut editor = Editor::new(editor_style(), cx);
                    editor.set_placeholder("Sticker text...".to_owned());
                    editor.set_text(&initial_s);
                    editor
                });
                cx.subscribe(&ed, |_, entity, event: &EditorEvent, cx| {
                    if matches!(event, EditorEvent::Edited) {
                        let txt = entity.read(cx).text().to_owned();
                        STATE.with(|s| {
                            let mut st = s.borrow_mut();
                            if st.spec.text != txt {
                                st.spec.text = txt;
                                st.dirty_preview = true;
                            }
                        });
                        cx.notify();
                    }
                })
                .detach();
                ed
            })
            .clone()
    })
}

fn ensure_search_editor(cx: &mut Context<Root>) -> Entity<Editor> {
    SEARCH_EDITOR.with(|cell| {
        cell.borrow_mut()
            .get_or_insert_with(|| {
                let ed = cx.new(|cx| {
                    let mut editor = Editor::new(editor_style(), cx);
                    editor.set_single_line(true);
                    editor.set_placeholder("Search characters...".to_owned());
                    editor
                });
                cx.subscribe(&ed, |_, entity, event: &EditorEvent, cx| {
                    if matches!(event, EditorEvent::Edited) {
                        let txt = entity.read(cx).text().to_owned();
                        STATE.with(|s| s.borrow_mut().char_search = txt);
                        cx.notify();
                    }
                })
                .detach();
                ed
            })
            .clone()
    })
}

fn step_row(
    id: &'static str,
    label: &'static str,
    value: f32,
    range: (f32, f32, f32),
    on_change: impl Fn(&mut StickerSpec, f32) + 'static,
    cx: &mut Context<Root>,
) -> AnyElement {
    let (step, min, max) = range;
    let dec = rc_step(on_change);
    let inc = dec.clone();
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(8.))
        .child(
            div()
                .text_size(px(12.))
                .text_color(color("--text-muted"))
                .child(format!("{label}: {value:.0}")),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(4.))
                .child(
                    action_chip(SharedString::from(format!("{id}-dec")), "-", false, false)
                        .on_click(cx.listener(move |_, _, _, cx| {
                            let f = &dec.0;
                            STATE.with(|s| {
                                let mut st = s.borrow_mut();
                                f(&mut st.spec, (value - step).clamp(min, max));
                                st.dirty_preview = true;
                            });
                            cx.notify();
                        })),
                )
                .child(
                    action_chip(SharedString::from(format!("{id}-inc")), "+", false, false)
                        .on_click(cx.listener(move |_, _, _, cx| {
                            let f = &inc.0;
                            STATE.with(|s| {
                                let mut st = s.borrow_mut();
                                f(&mut st.spec, (value + step).clamp(min, max));
                                st.dirty_preview = true;
                            });
                            cx.notify();
                        })),
                ),
        )
        .into_any_element()
}

struct RcStep<F>(std::rc::Rc<F>);
impl<F> Clone for RcStep<F> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}
impl<F> RcStep<F> {
    fn new(f: F) -> Self {
        Self(std::rc::Rc::new(f))
    }
}

fn rc_step<F>(f: F) -> RcStep<F> {
    RcStep::new(f)
}

impl Root {
    pub(in crate::ui) fn sekai_stickers_button(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !on() {
            return None;
        }
        let btn = div()
            .id("sekai-stickers-button")
            .size(px(32.))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .rounded(px(8.))
            .text_color(color("--interactive-text-default"))
            .hover(|s| {
                s.text_color(color("--interactive-text-active"))
                    .bg(color("--interactive-background-selected"))
            })
            .child(svg().path("icons/plugin_sekai_stickers.svg").size(px(20.)))
            .on_click(cx.listener(|this, _, _, cx| {
                this.open_sekai_stickers_modal(cx);
            }));
        Some(
            self.with_tip(
                "sekai-stickers-btn",
                Tip::text("Sekai Stickers", Side::Top),
                btn,
                cx,
            )
            .into_any_element(),
        )
    }

    pub(in crate::ui) fn open_sekai_stickers_modal(&mut self, cx: &mut Context<Self>) {
        if !on() {
            return;
        }
        STATE.with(|s| {
            let mut st = s.borrow_mut();
            st.open = true;
            st.dirty_preview = true;
        });
        let text = STATE.with(|s| s.borrow().spec.text.clone());
        ensure_text_editor(&text, cx);
        self.ensure_sekai_assets();
        cx.notify();
    }

    fn ensure_sekai_assets(&self) {
        let (need_fonts, img_key, img_url) = STATE.with(|s| {
            let mut st = s.borrow_mut();
            let need_f = !st.fonts_requested && st.fonts.is_empty();
            if need_f {
                st.fonts_requested = true;
            }
            let cdef = &CHARACTERS[st.spec.character_index.min(CHARACTERS.len() - 1)];
            let key = cdef.img.to_owned();
            let need_i =
                !st.base_images.contains_key(&key) && st.in_flight_images.insert(key.clone());
            (
                need_f,
                need_i.then_some(key),
                need_i.then(|| character_image_url(cdef.img)),
            )
        });
        if need_fonts {
            let _ = self.requests.send(Request::PluginSekaiFontLoad {
                key: FONT_FETCH_KEY.to_owned(),
                urls: vec![YURUKA_FONT_URL.to_owned(), SS_FANG_TANG_TI_URL.to_owned()],
            });
        }
        if let (Some(key), Some(url)) = (img_key, img_url) {
            let _ = self.requests.send(Request::PluginFetchBytes {
                key: format!("{IMG_FETCH_PREFIX}{key}"),
                url,
            });
        }
    }

    fn refresh_sekai_preview(&self) {
        STATE.with(|s| {
            let mut st = s.borrow_mut();
            if !st.dirty_preview {
                return;
            }
            st.dirty_preview = false;
            let cdef = &CHARACTERS[st.spec.character_index.min(CHARACTERS.len() - 1)];
            let base = st.base_images.get(cdef.img).map(Vec::as_slice);
            let refs: Vec<&[u8]> = st.fonts.iter().map(Vec::as_slice).collect();
            if let Ok((bgra, png)) = render_sticker_rgba_and_png(base, &refs, &st.spec) {
                if let Some(buf) = image::RgbaImage::from_raw(CANVAS_W, CANVAS_H, bgra) {
                    let frame = image::Frame::new(buf);
                    st.preview_image = Some(Arc::new(RenderImage::new(vec![frame])));
                }
                st.last_png = Some(png);
            }
        });
    }

    pub(in crate::ui) fn sekai_stickers_fetched(
        &mut self,
        key: &str,
        body: &Value,
        cx: &mut Context<Self>,
    ) -> bool {
        if key == FONT_FETCH_KEY {
            if let Some(arr) = body["fonts"].as_array() {
                let decoded: Vec<Vec<u8>> = arr
                    .iter()
                    .filter_map(|v| v.as_str())
                    .filter_map(|s| base64::engine::general_purpose::STANDARD.decode(s).ok())
                    .collect();
                STATE.with(|s| {
                    let mut st = s.borrow_mut();
                    st.fonts = decoded;
                    st.dirty_preview = true;
                });
                cx.notify();
            }
            return true;
        }
        if let Some(img_rel) = key.strip_prefix(IMG_FETCH_PREFIX) {
            STATE.with(|s| {
                let mut st = s.borrow_mut();
                st.in_flight_images.remove(img_rel);
                if body["ok"].as_bool() == Some(true)
                    && let Some(b64) = body["b64"].as_str()
                    && let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(b64)
                {
                    st.base_images.insert(img_rel.to_owned(), bytes);
                    st.dirty_preview = true;
                }
            });
            cx.notify();
            return true;
        }
        false
    }

    fn send_current_sticker(&mut self, cx: &mut Context<Self>) {
        self.refresh_sekai_preview();
        let Some(png) = STATE.with(|s| s.borrow().last_png.clone()) else {
            return;
        };
        let Some(ch) = self.channel else {
            self.put_app_toast("No active channel to send sticker".to_owned(), false, cx);
            return;
        };
        let dir = crate::storage::data_dir()
            .unwrap_or_else(std::env::temp_dir)
            .join("cache")
            .join("sekai_stickers");
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join(format!(
            "sticker-{}.png",
            chrono::Utc::now().timestamp_millis()
        ));
        if std::fs::write(&path, &png).is_err() {
            return;
        }
        self.attach_files(vec![path], cx);
        let _ = ch;
        if auto_close_modal() {
            STATE.with(|s| s.borrow_mut().open = false);
        }
        cx.notify();
    }

    fn copy_current_sticker(&mut self, cx: &mut Context<Self>) {
        self.refresh_sekai_preview();
        let Some(png) = STATE.with(|s| s.borrow().last_png.clone()) else {
            return;
        };
        #[cfg(windows)]
        {
            if let Ok(dyn_img) = image::load_from_memory(&png) {
                let rgba = dyn_img.to_rgba8();
                match crate::clipboard_image::write(&rgba) {
                    Ok(()) => {
                        self.put_app_toast("Sticker copied to clipboard!".to_owned(), true, cx)
                    }
                    Err(e) => self.put_app_toast(format!("Copy failed: {e}"), false, cx),
                }
            }
        }
        #[cfg(not(windows))]
        {
            cx.write_to_clipboard(gpui::ClipboardItem::new_image(&gpui::Image::from_bytes(
                gpui::ImageFormat::Png,
                png,
            )));
            self.put_app_toast("Sticker copied to clipboard!".to_owned(), true, cx);
        }
    }

    fn save_current_sticker(&mut self, cx: &mut Context<Self>) {
        self.refresh_sekai_preview();
        let Some(png) = STATE.with(|s| s.borrow().last_png.clone()) else {
            return;
        };
        let start_dir = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
        let rx = save_path(&start_dir, Some("sekai-sticker.png"), PNG_FILTERS, cx);
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(path))) = rx.await {
                let ok = std::fs::write(&path, &png).is_ok();
                let _ = this.update(cx, |root, cx| {
                    if ok {
                        root.put_app_toast("Saved sticker PNG".to_owned(), true, cx);
                    }
                });
            }
        })
        .detach();
    }

    pub(in crate::ui) fn sekai_stickers_dialog(
        &self,
        _window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let is_open = STATE.with(|s| s.borrow().open);
        if !is_open || !on() {
            return None;
        }
        self.ensure_sekai_assets();
        self.refresh_sekai_preview();

        let (spec, preview, picker_open, char_search) = STATE.with(|s| {
            let st = s.borrow();
            (
                st.spec.clone(),
                st.preview_image.clone(),
                st.picker_open,
                st.char_search.clone(),
            )
        });
        let cdef = &CHARACTERS[spec.character_index.min(CHARACTERS.len() - 1)];
        let text_ed = ensure_text_editor(&spec.text, cx);

        let body = if picker_open {
            let search_ed = ensure_search_editor(cx);
            let q = char_search.trim().to_ascii_lowercase();
            let filtered: Vec<usize> = CHARACTERS
                .iter()
                .enumerate()
                .filter(|(_, c)| {
                    q.is_empty()
                        || c.name.to_ascii_lowercase().contains(&q)
                        || c.character.to_ascii_lowercase().contains(&q)
                })
                .map(|(i, _)| i)
                .collect();
            let rows_len = filtered.len().div_ceil(4);
            let list_state = STATE.with(|s| {
                let st = s.borrow();
                if st.picker_list.item_count() != rows_len {
                    st.picker_list.reset(rows_len);
                }
                st.picker_list.clone()
            });
            div()
                .p(px(14.))
                .flex()
                .flex_col()
                .gap(px(10.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            div()
                                .flex_1()
                                .h(px(32.))
                                .px(px(10.))
                                .rounded(px(6.))
                                .bg(color("--input-background-default"))
                                .border_1()
                                .border_color(color("--border-subtle"))
                                .flex()
                                .items_center()
                                .child(search_ed),
                        )
                        .child(
                            action_chip("sekai-picker-back", "Back", false, false).on_click(
                                cx.listener(|_, _, _, cx| {
                                    STATE.with(|s| s.borrow_mut().picker_open = false);
                                    cx.notify();
                                }),
                            ),
                        ),
                )
                .child(
                    div().h(px(340.)).w_full().child(
                        list(
                            list_state,
                            cx.processor(move |_, row_idx: usize, _, cx| {
                                let start = row_idx * 4;
                                let mut cols = Vec::new();
                                for c_off in 0..4 {
                                    if let Some(&idx) = filtered.get(start + c_off) {
                                        let ch = &CHARACTERS[idx];
                                        let sel = idx == spec.character_index;
                                        cols.push(
                                            div()
                                                .id(SharedString::from(format!(
                                                    "sekai-char-{}",
                                                    ch.id
                                                )))
                                                .flex_1()
                                                .p(px(8.))
                                                .rounded(px(6.))
                                                .bg(color(if sel {
                                                    "--brand-500"
                                                } else {
                                                    "--background-base-low"
                                                }))
                                                .border_1()
                                                .border_color(color("--border-subtle"))
                                                .cursor_pointer()
                                                .hover(|s| s.bg(color("--background-mod-subtle")))
                                                .text_size(px(12.))
                                                .font_weight(FontWeight(600.))
                                                .text_color(color(if sel {
                                                    "--white"
                                                } else {
                                                    "--text-strong"
                                                }))
                                                .child(ch.name)
                                                .on_click(cx.listener(move |_, _, _, cx| {
                                                    let next = StickerSpec::for_character(idx);
                                                    let new_txt = next.text.clone();
                                                    STATE.with(|s| {
                                                        let mut st = s.borrow_mut();
                                                        st.spec = next;
                                                        st.picker_open = false;
                                                        st.dirty_preview = true;
                                                    });
                                                    TEXT_EDITOR.with(|c| {
                                                        if let Some(ed) = c.borrow().as_ref() {
                                                            ed.update(cx, |e, _| {
                                                                e.set_text(&new_txt)
                                                            });
                                                        }
                                                    });
                                                    cx.notify();
                                                }))
                                                .into_any_element(),
                                        );
                                    }
                                }
                                div()
                                    .w_full()
                                    .pb(px(6.))
                                    .flex()
                                    .gap(px(6.))
                                    .children(cols)
                                    .into_any_element()
                            }),
                        )
                        .size_full(),
                    ),
                )
                .into_any_element()
        } else {
            div()
                .p(px(16.))
                .flex()
                .gap(px(16.))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(10.))
                        .child(
                            div()
                                .w(px(CANVAS_W as f32))
                                .h(px(CANVAS_H as f32))
                                .rounded(px(8.))
                                .bg(color("--background-base-lowest"))
                                .border_1()
                                .border_color(color("--border-subtle"))
                                .flex()
                                .items_center()
                                .justify_center()
                                .children(preview.map(|im| {
                                    img(im).w(px(CANVAS_W as f32)).h(px(CANVAS_H as f32))
                                })),
                        )
                        .child(
                            div()
                                .w_full()
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(
                                    div()
                                        .text_size(px(12.))
                                        .font_weight(FontWeight(600.))
                                        .text_color(color("--text-strong"))
                                        .child(cdef.name),
                                )
                                .child(
                                    action_chip(
                                        "sekai-open-picker",
                                        "Pick Character",
                                        false,
                                        false,
                                    )
                                    .on_click(cx.listener(
                                        |_, _, _, cx| {
                                            STATE.with(|s| s.borrow_mut().picker_open = true);
                                            cx.notify();
                                        },
                                    )),
                                ),
                        ),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .child(
                            div()
                                .text_size(px(12.))
                                .font_weight(FontWeight(600.))
                                .text_color(color("--text-strong"))
                                .child("Text"),
                        )
                        .child(
                            div()
                                .h(px(64.))
                                .p(px(8.))
                                .rounded(px(6.))
                                .bg(color("--input-background-default"))
                                .border_1()
                                .border_color(color("--border-subtle"))
                                .child(text_ed.clone()),
                        )
                        .child(step_row(
                            "sekai-rot",
                            "Rotate",
                            spec.rotate,
                            (2.0, -45.0, 45.0),
                            |s, v| s.rotate = v,
                            cx,
                        ))
                        .child(step_row(
                            "sekai-size",
                            "Font Size",
                            spec.font_size,
                            (2.0, 12.0, 96.0),
                            |s, v| s.font_size = v,
                            cx,
                        ))
                        .child(step_row(
                            "sekai-space",
                            "Line Spacing",
                            spec.space_size,
                            (4.0, 12.0, 80.0),
                            |s, v| s.space_size = v,
                            cx,
                        ))
                        .child(step_row(
                            "sekai-x",
                            "Pos X",
                            spec.x,
                            (8.0, 0.0, CANVAS_W as f32),
                            |s, v| s.x = v,
                            cx,
                        ))
                        .child(step_row(
                            "sekai-y",
                            "Pos Y",
                            spec.y,
                            (8.0, 0.0, CANVAS_H as f32),
                            |s, v| s.y = v,
                            cx,
                        ))
                        .child(
                            div()
                                .pt(px(4.))
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(
                                    div()
                                        .text_size(px(12.))
                                        .text_color(color("--text-muted"))
                                        .child("Curve Text"),
                                )
                                .child(
                                    action_chip(
                                        "sekai-curve-toggle",
                                        if spec.curve {
                                            "Curved: On"
                                        } else {
                                            "Curved: Off"
                                        },
                                        spec.curve,
                                        false,
                                    )
                                    .on_click(cx.listener(
                                        |_, _, _, cx| {
                                            STATE.with(|s| {
                                                let mut st = s.borrow_mut();
                                                st.spec.curve = !st.spec.curve;
                                                st.dirty_preview = true;
                                            });
                                            cx.notify();
                                        },
                                    )),
                                ),
                        ),
                )
                .into_any_element()
        };

        let card = plugin_modal::shell("sekai-stickers-modal", 660.)
            .child(plugin_modal::header(
                "Sekai Stickers",
                None,
                cx.listener(|_, _, _, cx| {
                    STATE.with(|s| s.borrow_mut().open = false);
                    cx.notify();
                }),
            ))
            .child(body)
            .child(plugin_modal::footer(vec![
                action_chip("sekai-copy-btn", "Copy PNG", false, false)
                    .on_click(cx.listener(|this, _, _, cx| this.copy_current_sticker(cx)))
                    .into_any_element(),
                action_chip("sekai-save-btn", "Save PNG", false, false)
                    .on_click(cx.listener(|this, _, _, cx| this.save_current_sticker(cx)))
                    .into_any_element(),
                action_chip("sekai-send-btn", "Send Sticker", true, false)
                    .on_click(cx.listener(|this, _, _, cx| this.send_current_sticker(cx)))
                    .into_any_element(),
            ]));

        Some(plugin_modal::backdrop(
            "sekai-stickers-backdrop",
            card,
            cx.listener(|_, _, _, cx| {
                STATE.with(|s| s.borrow_mut().open = false);
                cx.notify();
            }),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn settings_auto_close_modal_toggle_works() {
        let mut s = crate::plugins::State::default();
        s.set_enabled(ID, true);
        assert!(s.value(ID, "AutoCloseModal") != Value::Bool(false));
        s.set_value(ID, "AutoCloseModal", &json!(false));
        assert_eq!(s.value(ID, "AutoCloseModal"), Value::Bool(false));
    }
}
