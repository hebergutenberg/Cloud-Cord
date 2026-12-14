//! CustomFolderIcons (`src/equicordplugins/customFolderIcons/index.tsx`, GPL-3.0-or-later):
//! custom PNG/image icons for server folders in the left rail and folder menu.

use super::super::{Root, color, editor_style};
use super::plugin_modal;
use crate::editor::{Editor, EditorEvent};
use crate::plugins::State;
use crate::plugins::custom_folder_icons::FolderIconsMap;
use gpui::{
    AnyElement, Context, Entity, Image, ImageFormat, ParentElement, PathPromptOptions,
    StatefulInteractiveElement, Styled, Subscription, div, prelude::*, px,
};
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

const ID: &str = "CustomFolderIcons";
const STORAGE_KEY: &str = "plugin-custom-folder-icons";

const IMAGE_FILTERS: &[super::super::native_dialog::FileFilter] = &[
    super::super::native_dialog::FileFilter {
        name: "Image files",
        spec: "*.png;*.jpg;*.jpeg;*.webp;*.gif;*.svg",
    },
    super::super::native_dialog::FileFilter {
        name: "All files",
        spec: "*.*",
    },
];

struct FolderIconDialog {
    folder_id: u64,
    size_pct: u32,
    url_ed: Entity<Editor>,
    _sub: Subscription,
}

#[derive(Default)]
struct Cache {
    loaded: bool,
    map: FolderIconsMap,
    local_images: HashMap<String, Option<Arc<Image>>>,
    dialog: Option<FolderIconDialog>,
}

thread_local! {
    static CACHE: RefCell<Cache> = RefCell::new(Cache::default());
}

fn read_solid(state: &State) -> Option<bool> {
    if !state.is_on(ID) {
        return None;
    }
    Some(state.value(ID, "solidIcon").as_bool().unwrap_or(false))
}

pub(in crate::ui) fn on() -> bool {
    !crate::plugins::bypassed() && crate::plugins::with(read_solid).is_some()
}

fn ensure_loaded(cache: &mut Cache) {
    if cache.loaded {
        return;
    }
    cache.loaded = true;
    if let Some(raw) = crate::storage::get(STORAGE_KEY).and_then(|v| v.as_str().map(str::to_owned))
    {
        cache.map = FolderIconsMap::from_str(&raw);
    }
}

fn persist(map: &FolderIconsMap) {
    crate::storage::set(STORAGE_KEY, serde_json::Value::String(map.to_json_string()));
}

pub(in crate::ui) fn close_modal() -> bool {
    CACHE.with(|c| c.borrow_mut().dialog.take().is_some())
}

fn format_for_path(path: &str) -> ImageFormat {
    let lower = path.to_ascii_lowercase();
    if lower.ends_with(".jpg") || lower.ends_with(".jpeg") {
        ImageFormat::Jpeg
    } else if lower.ends_with(".webp") {
        ImageFormat::Webp
    } else if lower.ends_with(".gif") {
        ImageFormat::Gif
    } else if lower.ends_with(".svg") {
        ImageFormat::Svg
    } else {
        ImageFormat::Png
    }
}

impl Root {
    pub(in crate::ui) fn custom_folder_icon(
        &self,
        folder_id: u64,
        cx: &mut Context<Self>,
    ) -> Option<(Arc<Image>, u32, bool)> {
        let solid = crate::plugins::with(read_solid)?;
        if crate::plugins::bypassed() {
            return None;
        }
        let (src, size_pct) = CACHE.with(|c| {
            let mut st = c.borrow_mut();
            ensure_loaded(&mut st);
            st.map
                .get(folder_id)
                .map(|entry| (entry.url.clone(), entry.clamped_size()))
        })?;
        let image = if src.starts_with("http://") || src.starts_with("https://") {
            let key = format!("plugin-folder-icon:{src}");
            let cached = self.images.get(&key).cloned();
            if cached.is_none() && !self.requested.contains(&key) {
                let root = self.weak.clone();
                cx.defer(move |cx| {
                    let _ = root.update(cx, |this, cx| {
                        this.request_image(key, src);
                        cx.notify();
                    });
                });
            }
            cached
        } else {
            CACHE.with(|c| {
                let mut st = c.borrow_mut();
                if let Some(cached) = st.local_images.get(&src) {
                    return cached.clone();
                }
                let loaded = std::fs::read(&src)
                    .ok()
                    .map(|bytes| Arc::new(Image::from_bytes(format_for_path(&src), bytes)));
                st.local_images.insert(src, loaded.clone());
                loaded
            })
        }?;
        Some((image, size_pct, solid))
    }

    pub(in crate::ui) fn open_custom_folder_icon_modal(
        &mut self,
        folder_id: u64,
        cx: &mut Context<Self>,
    ) {
        let (existing_url, existing_size) = CACHE.with(|c| {
            let mut st = c.borrow_mut();
            ensure_loaded(&mut st);
            st.map
                .get(folder_id)
                .map(|e| (e.url.clone(), e.clamped_size()))
                .unwrap_or_else(|| (String::new(), 100))
        });
        let url_ed = cx.new(|cx| {
            let mut e = Editor::new(editor_style(), cx);
            e.set_single_line(true);
            e.set_text(&existing_url);
            e.set_placeholder("Local file path or HTTPS image URL...".to_owned());
            e
        });
        let sub = cx.subscribe(&url_ed, |this, _, event: &EditorEvent, cx| {
            if matches!(event, EditorEvent::Submit(_)) {
                this.save_custom_folder_icon_modal(cx);
            } else if matches!(event, EditorEvent::Cancel) {
                close_modal();
                cx.notify();
            }
        });
        CACHE.with(|c| {
            c.borrow_mut().dialog = Some(FolderIconDialog {
                folder_id,
                size_pct: existing_size,
                url_ed,
                _sub: sub,
            });
        });
        cx.notify();
    }

    fn save_custom_folder_icon_modal(&mut self, cx: &mut Context<Self>) {
        CACHE.with(|c| {
            let mut st = c.borrow_mut();
            let Some(dlg) = st.dialog.take() else {
                return;
            };
            let url = dlg.url_ed.read(cx).text().trim().to_owned();
            ensure_loaded(&mut st);
            st.local_images.remove(&url);
            st.map.set(dlg.folder_id, url, dlg.size_pct);
            persist(&st.map);
        });
        cx.notify();
    }

    fn pick_custom_folder_icon_file(&mut self, cx: &mut Context<Self>) {
        let chosen = super::super::native_dialog::open_paths(
            PathPromptOptions {
                files: true,
                directories: false,
                multiple: false,
                prompt: Some("Select Folder Icon".into()),
            },
            IMAGE_FILTERS,
            cx,
        );
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = chosen.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let path_str = path.to_string_lossy().into_owned();
            let _ = this.update(cx, |_, cx| {
                CACHE.with(|c| {
                    if let Some(dlg) = c.borrow().dialog.as_ref() {
                        dlg.url_ed.update(cx, |e, _| e.set_text(&path_str));
                    }
                });
                cx.notify();
            });
        })
        .detach();
    }

    pub(in crate::ui) fn custom_folder_icon_modal(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        CACHE.with(|c| {
            let st = c.borrow();
            let dlg = st.dialog.as_ref()?;
            let url_ed = dlg.url_ed.clone();
            let size_pct = dlg.size_pct;
            let folder_id = dlg.folder_id;
            let card = plugin_modal::shell("custom-folder-icon-modal", 420.)
                .child(plugin_modal::header(
                    "Custom Folder Icon",
                    Some("Pick a local PNG/GIF/WebP or enter an image URL.".to_owned()),
                    cx.listener(|_, _, _, cx| {
                        close_modal();
                        cx.notify();
                    }),
                ))
                .child(
                    div()
                        .px(px(20.))
                        .pb(px(16.))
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
                                        .px(px(10.))
                                        .py(px(6.))
                                        .rounded(px(6.))
                                        .bg(color("--input-background-default"))
                                        .border_1()
                                        .border_color(color("--input-border-default"))
                                        .child(url_ed),
                                )
                                .child(
                                    super::action_chip("cfi-browse", "Browse", false, false)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.pick_custom_folder_icon_file(cx);
                                        })),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(
                                    div()
                                        .text_size(px(13.))
                                        .text_color(color("--text-default"))
                                        .child(format!("Icon Size: {size_pct}%")),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(6.))
                                        .child(
                                            super::action_chip("cfi-smaller", "-", false, false)
                                                .on_click(cx.listener(|_, _, _, cx| {
                                                    CACHE.with(|cell| {
                                                        if let Some(d) =
                                                            cell.borrow_mut().dialog.as_mut()
                                                        {
                                                            d.size_pct = d
                                                                .size_pct
                                                                .saturating_sub(10)
                                                                .max(20);
                                                        }
                                                    });
                                                    cx.notify();
                                                })),
                                        )
                                        .child(
                                            super::action_chip("cfi-larger", "+", false, false)
                                                .on_click(cx.listener(|_, _, _, cx| {
                                                    CACHE.with(|cell| {
                                                        if let Some(d) =
                                                            cell.borrow_mut().dialog.as_mut()
                                                        {
                                                            d.size_pct = (d.size_pct + 10).min(100);
                                                        }
                                                    });
                                                    cx.notify();
                                                })),
                                        ),
                                ),
                        ),
                )
                .child(plugin_modal::footer(vec![
                    plugin_modal::secondary_button(
                        "cfi-clear",
                        "Remove Icon",
                        cx.listener(move |_, _, _, cx| {
                            CACHE.with(|cell| {
                                let mut st = cell.borrow_mut();
                                st.dialog = None;
                                ensure_loaded(&mut st);
                                st.map.remove(folder_id);
                                persist(&st.map);
                            });
                            cx.notify();
                        }),
                    ),
                    plugin_modal::primary_button(
                        "cfi-save",
                        "Save",
                        cx.listener(|this, _, _, cx| {
                            this.save_custom_folder_icon_modal(cx);
                        }),
                    ),
                ]));
            Some(plugin_modal::backdrop(
                "custom-folder-icon-backdrop",
                card,
                cx.listener(|_, _, _, cx| {
                    close_modal();
                    cx.notify();
                }),
            ))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_by_default_and_reads_solid_icon() {
        let mut state = State::default();
        assert!(read_solid(&state).is_none());
        state.set_enabled(ID, true);
        assert_eq!(read_solid(&state), Some(false));
    }
}
