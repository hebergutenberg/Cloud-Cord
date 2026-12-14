//! GifCollections UI hooks: GIF picker collection tiles/view, context menus, rename/create/info/move modals,
//! and import/export/sort settings card (Equicord `src/equicordplugins/gifCollections`, GPL-3.0-or-later).

use super::super::context_menu::{Act, Entry, Row, Target};
use super::super::{Root, color, editor_style};
use super::{action_chip, plugin_modal};
use crate::editor::Editor;
use crate::plugins::gif_collections::{
    AddResult, Collection, DEFAULT_EMPTY_IMAGE, GifEntry, ID, add_to_collection, clear_all,
    collection_cover, create_collection, delete_collection, export_json, find_collection, find_gif,
    import_json, make_item_id, move_gif, remove_gif, rename_collection, sorted_collections,
    strip_prefix,
};
use gpui::{
    AnyElement, AppContext as _, ClipboardItem, Context, Entity, FontWeight, InteractiveElement,
    IntoElement, ParentElement, SharedString, StatefulInteractiveElement, Styled, Window, div, px,
};
use serde_json::Value;
use std::cell::RefCell;

#[derive(Clone)]
enum ModalKind {
    Create(GifEntry),
    Rename { old_name: String },
    MoveGif { gif_id: String, current_col: String },
    CollectionInfo(Collection),
    GifInfo(GifEntry),
    ImportJson,
}

#[derive(Default)]
struct Holder {
    modal: Option<ModalKind>,
    input: Option<Entity<Editor>>,
    needs_focus: bool,
    confirm_reset: bool,
    confirm_delete: Option<String>,
}

thread_local! {
    static HOLDER: RefCell<Holder> = RefCell::new(Holder::default());
}

pub(in crate::ui) fn on() -> bool {
    !crate::plugins::bypassed() && crate::plugins::with(|s| s.is_on(ID))
}

fn flag(key: &str) -> bool {
    on() && crate::plugins::with(|s| s.value(ID, key) == Value::Bool(true))
}

fn text(key: &str) -> String {
    crate::plugins::with(|s| s.value(ID, key).as_str().unwrap_or("").to_owned())
}

fn int_of(state: &crate::plugins::State, key: &str) -> i64 {
    state
        .value(ID, key)
        .as_i64()
        .or_else(|| state.value(ID, key).as_f64().map(|n| n as i64))
        .unwrap_or(1)
}

pub(in crate::ui) fn item_prefix() -> String {
    let p = text("itemPrefix");
    if p.is_empty() {
        "gc-item:".to_owned()
    } else {
        p
    }
}

pub(in crate::ui) fn collection_prefix() -> String {
    let p = text("collectionPrefix");
    if p.is_empty() { "gc:".to_owned() } else { p }
}

pub(in crate::ui) fn only_show_collections() -> bool {
    flag("onlyShowCollections")
}

pub(in crate::ui) fn stop_warnings() -> bool {
    flag("stopWarnings")
}

pub(in crate::ui) fn show_copy_image_link() -> bool {
    flag("showCopyImageLink")
}

pub(in crate::ui) fn prevent_duplicates() -> bool {
    flag("preventDuplicates")
}

pub(in crate::ui) fn empty_image_url() -> String {
    let raw = text("defaultEmptyCollectionImage");
    if raw.trim().is_empty() {
        DEFAULT_EMPTY_IMAGE.to_owned()
    } else {
        raw
    }
}

pub(in crate::ui) fn sort_type() -> i64 {
    crate::plugins::with(|state| int_of(state, "collectionsSortType")).clamp(1, 3)
}

pub(in crate::ui) fn sort_order() -> String {
    let ord = text("collectionsSortOrder");
    if ord.eq_ignore_ascii_case("desc") {
        "desc".to_owned()
    } else {
        "asc".to_owned()
    }
}

pub(in crate::ui) fn close_modal() -> bool {
    HOLDER.with(|h| {
        let mut h = h.borrow_mut();
        let was = h.modal.is_some();
        h.modal = None;
        h.input = None;
        h.needs_focus = false;
        h.confirm_delete = None;
        was
    })
}

#[cfg(feature = "capture")]
pub(in crate::ui) fn editors() -> Vec<Entity<Editor>> {
    HOLDER.with(|h| h.borrow().input.iter().cloned().collect())
}

pub(in crate::ui) fn gif_collections_add_sub_label() -> &'static str {
    "Add to Collection"
}

pub(in crate::ui) fn gif_collections_copy_link_label() -> &'static str {
    "Copy Image Link"
}

pub(in crate::ui) fn gif_collections_copied_toast() -> String {
    "Copied image link.".to_owned()
}

pub(in crate::ui) fn gif_collections_collection_labels(
    confirming_delete: bool,
) -> (&'static str, &'static str, &'static str) {
    (
        "Rename Collection",
        "Collection Information",
        if confirming_delete {
            "Confirm Delete Collection"
        } else {
            "Delete Collection"
        },
    )
}

pub(in crate::ui) fn gif_collections_item_labels()
-> (&'static str, &'static str, &'static str, &'static str) {
    (
        "GIF Information",
        "Copy Image Link",
        "Move To Collection",
        "Remove from Collection",
    )
}

pub(in crate::ui) fn gif_collections_sub_entries(gif_url: Option<&str>) -> Vec<(String, bool)> {
    let prefix = collection_prefix();
    let mut out = vec![("Create Collection...".to_owned(), false)];
    for col in sorted_collections(sort_type(), &sort_order(), &prefix) {
        let display = strip_prefix(&col.name, &prefix);
        let has = gif_url.is_some_and(|u| col.gifs.iter().any(|g| g.url == u));
        out.push((display, has));
    }
    out
}

impl Root {
    pub(in crate::ui) fn gif_collections_tiles(&self) -> Vec<(String, String, String)> {
        if !on() {
            return Vec::new();
        }
        let prefix = collection_prefix();
        let fallback = empty_image_url();
        sorted_collections(sort_type(), &sort_order(), &prefix)
            .into_iter()
            .map(|col| {
                let display = strip_prefix(&col.name, &prefix);
                let cover = collection_cover(&col, &fallback).to_owned();
                (col.name, display, cover)
            })
            .collect()
    }

    pub(in crate::ui) fn gif_collection_entries(
        &self,
        col_name: &str,
        query: &str,
    ) -> Vec<(String, String, String, u32, u32)> {
        let Some(col) = find_collection(col_name) else {
            return Vec::new();
        };
        let q = query.trim().to_ascii_lowercase();
        col.gifs
            .into_iter()
            .filter(|g| {
                q.is_empty()
                    || g.url.to_ascii_lowercase().contains(&q)
                    || g.src.to_ascii_lowercase().contains(&q)
            })
            .map(|g| (g.id, g.url, g.src, g.width.max(200), g.height.max(160)))
            .collect()
    }

    pub(in crate::ui) fn gif_collections_open_create(
        &mut self,
        url: String,
        src: String,
        width: u32,
        height: u32,
        cx: &mut Context<Self>,
    ) {
        let ed = cx.new(|cx| {
            let mut ed = Editor::new(editor_style(), cx);
            ed.set_single_line(true);
            ed
        });
        ed.update(cx, |ed, _| {
            ed.set_placeholder("Collection name...".to_owned())
        });
        let entry = GifEntry {
            id: make_item_id(&item_prefix(), 1),
            src: if src.is_empty() { url.clone() } else { src },
            url,
            width: width.max(200),
            height: height.max(160),
            added_at: crate::plugins::gif_collections::now_ms(),
        };
        HOLDER.with(|h| {
            let mut h = h.borrow_mut();
            h.modal = Some(ModalKind::Create(entry));
            h.input = Some(ed);
            h.needs_focus = true;
        });
        cx.notify();
    }

    pub(in crate::ui) fn gif_collections_open_rename(
        &mut self,
        col_name: String,
        cx: &mut Context<Self>,
    ) {
        let initial = strip_prefix(&col_name, &collection_prefix());
        let ed = cx.new(|cx| {
            let mut ed = Editor::new(editor_style(), cx);
            ed.set_single_line(true);
            ed
        });
        ed.update(cx, |ed, _| {
            ed.set_text(&initial);
            ed.set_placeholder("New collection name...".to_owned());
        });
        HOLDER.with(|h| {
            let mut h = h.borrow_mut();
            h.modal = Some(ModalKind::Rename { old_name: col_name });
            h.input = Some(ed);
            h.needs_focus = true;
        });
        cx.notify();
    }

    pub(in crate::ui) fn gif_collections_open_info_collection(
        &mut self,
        col_name: &str,
        cx: &mut Context<Self>,
    ) {
        if let Some(col) = find_collection(col_name) {
            HOLDER.with(|h| {
                let mut h = h.borrow_mut();
                h.modal = Some(ModalKind::CollectionInfo(col));
                h.input = None;
            });
            cx.notify();
        }
    }

    pub(in crate::ui) fn gif_collections_open_info_gif(
        &mut self,
        gif_id: &str,
        cx: &mut Context<Self>,
    ) {
        if let Some((_, gif)) = find_gif(gif_id) {
            HOLDER.with(|h| {
                let mut h = h.borrow_mut();
                h.modal = Some(ModalKind::GifInfo(gif));
                h.input = None;
            });
            cx.notify();
        }
    }

    pub(in crate::ui) fn gif_collections_open_move(
        &mut self,
        gif_id: String,
        cx: &mut Context<Self>,
    ) {
        let current = find_gif(&gif_id).map(|(c, _)| c).unwrap_or_default();
        HOLDER.with(|h| {
            let mut h = h.borrow_mut();
            h.modal = Some(ModalKind::MoveGif {
                gif_id,
                current_col: current,
            });
            h.input = None;
        });
        cx.notify();
    }

    pub(in crate::ui) fn gif_collections_add(
        &mut self,
        collection_name: &str,
        url: String,
        src: String,
        width: u32,
        height: u32,
        cx: &mut Context<Self>,
    ) {
        let entry = GifEntry {
            id: String::new(),
            src: if src.is_empty() { url.clone() } else { src },
            url,
            width: width.max(200),
            height: height.max(160),
            added_at: 0,
        };
        match add_to_collection(collection_name, entry, &item_prefix(), prevent_duplicates()) {
            AddResult::Added => self.show_success_toast("Added GIF to collection.".to_owned(), cx),
            AddResult::Duplicate => self.put_app_toast(
                "That GIF is already in this collection.".to_owned(),
                false,
                cx,
            ),
            AddResult::MissingCollection => {
                self.put_app_toast("Collection not found.".to_owned(), false, cx)
            }
        }
        cx.notify();
    }

    pub(in crate::ui) fn gif_collections_confirming_delete(&self, name: &str) -> bool {
        HOLDER.with(|h| h.borrow().confirm_delete.as_deref() == Some(name))
    }

    pub(in crate::ui) fn gif_collections_run_sub(
        &mut self,
        index: usize,
        gif: (String, String, u32, u32),
        cx: &mut Context<Self>,
    ) {
        if index == 0 {
            self.gif_collections_open_create(gif.0, gif.1, gif.2, gif.3, cx);
            return;
        }
        let prefix = collection_prefix();
        let cols = sorted_collections(sort_type(), &sort_order(), &prefix);
        if let Some(col) = cols.into_iter().nth(index - 1) {
            self.gif_collections_add(&col.name, gif.0, gif.1, gif.2, gif.3, cx);
        }
    }

    pub(in crate::ui) fn gc_target_gif(
        &self,
        target: Target,
    ) -> Option<(String, String, u32, u32)> {
        match target {
            Target::Image => self
                .context
                .image_target
                .as_ref()
                .map(|(url, _)| (url.clone(), url.clone(), 240, 180)),
            Target::PickerGif | Target::PickerCollectionGif => {
                self.context.gc_gif.clone().or_else(|| {
                    self.context
                        .gif_link
                        .as_ref()
                        .map(|u| (u.clone(), u.clone(), 240, 180))
                })
            }
            _ => None,
        }
    }

    pub(in crate::ui) fn with_gif_collections_rows(
        &self,
        mut items: Vec<Entry>,
        target: Target,
    ) -> Vec<Entry> {
        if !on() || !matches!(target, Target::PickerGif | Target::Image) {
            return items;
        }
        if !items.is_empty() && items.last() != Some(&Entry::Separator) {
            items.push(Entry::Separator);
        }
        items.push(Entry::Row(
            Row::new(Act::PluginGcAddSub, gif_collections_add_sub_label()).caret(),
        ));
        if show_copy_image_link() {
            items.push(Entry::Row(Row::new(
                Act::PluginGcCopyUrl,
                gif_collections_copy_link_label(),
            )));
        }
        items
    }

    pub(in crate::ui) fn gif_collections_delete_collection(
        &mut self,
        name: &str,
        confirmed: bool,
        cx: &mut Context<Self>,
    ) {
        let second_click = HOLDER.with(|h| h.borrow().confirm_delete.as_deref() == Some(name));
        if stop_warnings() || confirmed || second_click {
            delete_collection(name);
            HOLDER.with(|h| h.borrow_mut().confirm_delete = None);
            if let Some(gifs) = self.gifs.as_mut()
                && gifs.view == super::super::gifs::GifView::Collection(name.to_owned())
            {
                gifs.view = super::super::gifs::GifView::Categories;
            }
            self.show_success_toast("Collection deleted.".to_owned(), cx);
        } else {
            HOLDER.with(|h| h.borrow_mut().confirm_delete = Some(name.to_owned()));
            self.put_app_toast(
                "Click Delete again to confirm removing this collection.".to_owned(),
                false,
                cx,
            );
        }
        cx.notify();
    }

    pub(in crate::ui) fn gif_collections_remove_gif(
        &mut self,
        gif_id: &str,
        cx: &mut Context<Self>,
    ) {
        if remove_gif(gif_id).is_some() {
            self.show_success_toast("Removed GIF from collection.".to_owned(), cx);
            cx.notify();
        }
    }

    pub(in crate::ui) fn gif_collections_settings(&self, cx: &mut Context<Self>) -> AnyElement {
        let st = sort_type();
        let so = sort_order();
        let count = sorted_collections(st, &so, &collection_prefix()).len();
        let confirming_reset = HOLDER.with(|h| h.borrow().confirm_reset);

        div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .p(px(12.))
            .rounded(px(8.))
            .bg(color("--background-base-lowest"))
            .border_1()
            .border_color(color("--border-subtle"))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(14.))
                            .font_weight(FontWeight(600.))
                            .text_color(color("--text-strong"))
                            .child(format!("GIF Collections ({count})")),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(px(6.))
                            .child(
                                action_chip("gc-sort-name", "Name", st == 1, false).on_click(
                                    cx.listener(|_, _, _, cx| {
                                        crate::plugins::update(|s| {
                                            s.set_value(ID, "collectionsSortType", &Value::from(1));
                                        });
                                        cx.notify();
                                    }),
                                ),
                            )
                            .child(
                                action_chip("gc-sort-created", "Created", st == 2, false).on_click(
                                    cx.listener(|_, _, _, cx| {
                                        crate::plugins::update(|s| {
                                            s.set_value(ID, "collectionsSortType", &Value::from(2));
                                        });
                                        cx.notify();
                                    }),
                                ),
                            )
                            .child(
                                action_chip("gc-sort-updated", "Updated", st == 3, false).on_click(
                                    cx.listener(|_, _, _, cx| {
                                        crate::plugins::update(|s| {
                                            s.set_value(ID, "collectionsSortType", &Value::from(3));
                                        });
                                        cx.notify();
                                    }),
                                ),
                            )
                            .child(
                                action_chip(
                                    "gc-sort-order",
                                    if so == "desc" { "Desc" } else { "Asc" },
                                    so == "desc",
                                    false,
                                )
                                .on_click(cx.listener(
                                    move |_, _, _, cx| {
                                        let next = if sort_order() == "desc" {
                                            "asc"
                                        } else {
                                            "desc"
                                        };
                                        crate::plugins::update(|s| {
                                            s.set_value(
                                                ID,
                                                "collectionsSortOrder",
                                                &Value::String(next.to_owned()),
                                            );
                                        });
                                        cx.notify();
                                    },
                                )),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(8.))
                    .child(
                        action_chip("gc-import-btn", "Import GIFs JSON", false, false).on_click(
                            cx.listener(|_, _, window, cx| {
                                let ed = cx.new(|cx| Editor::new(editor_style(), cx));
                                ed.update(cx, |ed, _| {
                                    ed.set_placeholder(
                                        "Paste exported GifCollections JSON...".to_owned(),
                                    );
                                });
                                window.focus(&gpui::Focusable::focus_handle(ed.read(cx), cx), cx);
                                HOLDER.with(|h| {
                                    let mut h = h.borrow_mut();
                                    h.modal = Some(ModalKind::ImportJson);
                                    h.input = Some(ed);
                                });
                                cx.notify();
                            }),
                        ),
                    )
                    .child(
                        action_chip("gc-export-btn", "Export JSON to Clipboard", false, false)
                            .on_click(cx.listener(|this, _, _, cx| {
                                let raw = export_json();
                                cx.write_to_clipboard(ClipboardItem::new_string(raw));
                                this.show_success_toast(
                                    "Exported GIF collections to clipboard.".to_owned(),
                                    cx,
                                );
                            })),
                    )
                    .child(
                        action_chip(
                            "gc-reset-btn",
                            if confirming_reset {
                                "Confirm Reset All?"
                            } else {
                                "Reset Collections"
                            },
                            confirming_reset,
                            false,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            let ready =
                                stop_warnings() || HOLDER.with(|h| h.borrow().confirm_reset);
                            if ready {
                                clear_all();
                                if let Some(gifs) = this.gifs.as_mut()
                                    && matches!(
                                        gifs.view,
                                        super::super::gifs::GifView::Collection(_)
                                    )
                                {
                                    gifs.view = super::super::gifs::GifView::Categories;
                                }
                                HOLDER.with(|h| h.borrow_mut().confirm_reset = false);
                                this.show_success_toast(
                                    "Cleared all GIF collections.".to_owned(),
                                    cx,
                                );
                            } else {
                                HOLDER.with(|h| h.borrow_mut().confirm_reset = true);
                            }
                            cx.notify();
                        })),
                    ),
            )
            .into_any_element()
    }

    pub(in crate::ui) fn gif_collections_dialog(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (modal, input) = HOLDER.with(|h| {
            let h = h.borrow();
            (h.modal.clone(), h.input.clone())
        });
        let modal = modal?;
        if HOLDER.with(|h| std::mem::take(&mut h.borrow_mut().needs_focus))
            && let Some(ed) = input.as_ref()
        {
            window.focus(&gpui::Focusable::focus_handle(ed.read(cx), cx), cx);
        }

        let (title, subtitle, body, footer): (&str, &str, AnyElement, AnyElement) = match modal {
            ModalKind::Create(entry) => {
                let ed = input.clone()?;
                let prefix = collection_prefix();
                let body = div()
                    .px(px(16.))
                    .py(px(12.))
                    .child(
                        div()
                            .px(px(10.))
                            .py(px(8.))
                            .rounded(px(6.))
                            .bg(color("--input-background-default"))
                            .border_1()
                            .border_color(color("--input-border-default"))
                            .child(ed.clone()),
                    )
                    .into_any_element();
                let entry_click = entry;
                let ed_click = ed;
                let footer = plugin_modal::footer(vec![
                    plugin_modal::secondary_button(
                        "gc-create-cancel",
                        "Cancel",
                        cx.listener(|_, _, _, cx| {
                            close_modal();
                            cx.notify();
                        }),
                    ),
                    plugin_modal::primary_button(
                        "gc-create-save",
                        "Create",
                        cx.listener(move |this, _, _, cx| {
                            let name = ed_click.read(cx).text().trim().to_owned();
                            match create_collection(&name, &prefix, Some(entry_click.clone())) {
                                Ok(_) => {
                                    close_modal();
                                    this.show_success_toast("Collection created.".to_owned(), cx);
                                }
                                Err(err) => this.put_app_toast(err, false, cx),
                            }
                            cx.notify();
                        }),
                    ),
                ])
                .into_any_element();
                (
                    "Create Collection",
                    "Create a new GIF collection and save this GIF inside it.",
                    body,
                    footer,
                )
            }
            ModalKind::Rename { old_name } => {
                let ed = input.clone()?;
                let prefix = collection_prefix();
                let body = div()
                    .px(px(16.))
                    .py(px(12.))
                    .child(
                        div()
                            .px(px(10.))
                            .py(px(8.))
                            .rounded(px(6.))
                            .bg(color("--input-background-default"))
                            .border_1()
                            .border_color(color("--input-border-default"))
                            .child(ed.clone()),
                    )
                    .into_any_element();
                let ed_click = ed;
                let old_click = old_name;
                let footer = plugin_modal::footer(vec![
                    plugin_modal::secondary_button(
                        "gc-rename-cancel",
                        "Cancel",
                        cx.listener(|_, _, _, cx| {
                            close_modal();
                            cx.notify();
                        }),
                    ),
                    plugin_modal::primary_button(
                        "gc-rename-save",
                        "Rename",
                        cx.listener(move |this, _, _, cx| {
                            let new_name = ed_click.read(cx).text().trim().to_owned();
                            match rename_collection(&old_click, &new_name, &prefix) {
                                Ok(full_new) => {
                                    close_modal();
                                    if let Some(gifs) = this.gifs.as_mut()
                                        && gifs.view
                                            == super::super::gifs::GifView::Collection(
                                                old_click.clone(),
                                            )
                                    {
                                        gifs.view =
                                            super::super::gifs::GifView::Collection(full_new);
                                    }
                                    this.show_success_toast("Collection renamed.".to_owned(), cx);
                                }
                                Err(err) => this.put_app_toast(err, false, cx),
                            }
                            cx.notify();
                        }),
                    ),
                ])
                .into_any_element();
                (
                    "Rename Collection",
                    "Enter a new name (up to 24 characters).",
                    body,
                    footer,
                )
            }
            ModalKind::MoveGif {
                gif_id,
                current_col,
            } => {
                let prefix = collection_prefix();
                let choices: Vec<Collection> =
                    sorted_collections(sort_type(), &sort_order(), &prefix)
                        .into_iter()
                        .filter(|c| c.name != current_col)
                        .collect();
                let mut rows = div().px(px(16.)).py(px(12.)).flex().flex_col().gap(px(6.));
                if choices.is_empty() {
                    rows = rows.child(
                        div()
                            .text_size(px(13.))
                            .text_color(color("--text-muted"))
                            .child("No other collections exist yet."),
                    );
                } else {
                    for (idx, col) in choices.into_iter().enumerate() {
                        let label = strip_prefix(&col.name, &prefix);
                        let target_col = col.name.clone();
                        let gid = gif_id.clone();
                        rows = rows.child(
                            div()
                                .id(SharedString::from(format!("gc-move-target-{idx}")))
                                .px(px(12.))
                                .py(px(8.))
                                .rounded(px(6.))
                                .bg(color("--background-mod-subtle"))
                                .hover(|s| s.bg(color("--background-mod-strong")))
                                .cursor_pointer()
                                .text_size(px(13.))
                                .text_color(color("--text-strong"))
                                .child(label)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if move_gif(&gid, &target_col) {
                                        close_modal();
                                        this.show_success_toast("Moved GIF.".to_owned(), cx);
                                    }
                                    cx.notify();
                                })),
                        );
                    }
                }
                let footer = plugin_modal::footer(vec![plugin_modal::secondary_button(
                    "gc-move-close",
                    "Close",
                    cx.listener(|_, _, _, cx| {
                        close_modal();
                        cx.notify();
                    }),
                )])
                .into_any_element();
                (
                    "Move To Collection",
                    "Select a target collection.",
                    rows.into_any_element(),
                    footer,
                )
            }
            ModalKind::CollectionInfo(col) => {
                let display = strip_prefix(&col.name, &collection_prefix());
                let body = div()
                    .px(px(16.))
                    .py(px(12.))
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(info_row("Name", display))
                    .child(info_row("GIFs", col.gifs.len().to_string()))
                    .child(info_row(
                        "Created At (epoch ms)",
                        col.created_at.to_string(),
                    ))
                    .child(info_row(
                        "Last Updated (epoch ms)",
                        col.last_updated.to_string(),
                    ))
                    .into_any_element();
                let footer = plugin_modal::footer(vec![plugin_modal::secondary_button(
                    "gc-info-close",
                    "Close",
                    cx.listener(|_, _, _, cx| {
                        close_modal();
                        cx.notify();
                    }),
                )])
                .into_any_element();
                (
                    "Collection Information",
                    "Stored metadata for this GIF collection.",
                    body,
                    footer,
                )
            }
            ModalKind::GifInfo(gif) => {
                let body = div()
                    .px(px(16.))
                    .py(px(12.))
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(info_row("URL", gif.url))
                    .child(info_row(
                        "Dimensions",
                        format!("{} x {}", gif.width, gif.height),
                    ))
                    .child(info_row("Added At (epoch ms)", gif.added_at.to_string()))
                    .into_any_element();
                let footer = plugin_modal::footer(vec![plugin_modal::secondary_button(
                    "gc-gifinfo-close",
                    "Close",
                    cx.listener(|_, _, _, cx| {
                        close_modal();
                        cx.notify();
                    }),
                )])
                .into_any_element();
                ("GIF Information", "Stored GIF properties.", body, footer)
            }
            ModalKind::ImportJson => {
                let ed = input?;
                let body = div()
                    .px(px(16.))
                    .py(px(12.))
                    .child(
                        div()
                            .h(px(120.))
                            .px(px(10.))
                            .py(px(8.))
                            .rounded(px(6.))
                            .bg(color("--input-background-default"))
                            .border_1()
                            .border_color(color("--input-border-default"))
                            .child(ed.clone()),
                    )
                    .into_any_element();
                let ed_click = ed;
                let footer = plugin_modal::footer(vec![
                    plugin_modal::secondary_button(
                        "gc-import-cancel",
                        "Cancel",
                        cx.listener(|_, _, _, cx| {
                            close_modal();
                            cx.notify();
                        }),
                    ),
                    plugin_modal::primary_button(
                        "gc-import-run",
                        "Import",
                        cx.listener(move |this, _, _, cx| {
                            let raw = ed_click.read(cx).text().to_owned();
                            match import_json(&raw, &collection_prefix(), &item_prefix()) {
                                Ok(n) => {
                                    close_modal();
                                    this.show_success_toast(
                                        format!("Imported {n} collections."),
                                        cx,
                                    );
                                }
                                Err(err) => this.put_app_toast(err, false, cx),
                            }
                            cx.notify();
                        }),
                    ),
                ])
                .into_any_element();
                (
                    "Import GIF Collections",
                    "Paste JSON exported from Equicord or CloudCord.",
                    body,
                    footer,
                )
            }
        };

        let card = plugin_modal::shell("gif-collections-modal", 460.)
            .child(plugin_modal::header(
                title,
                Some(subtitle.to_owned()),
                cx.listener(|_, _, _, cx| {
                    close_modal();
                    cx.notify();
                }),
            ))
            .child(body)
            .child(footer);
        Some(plugin_modal::backdrop(
            "gif-collections-backdrop",
            card,
            cx.listener(|_, _, _, cx| {
                close_modal();
                cx.notify();
            }),
        ))
    }
}

fn info_row(label: &str, value: String) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap(px(2.))
        .child(
            div()
                .text_size(px(11.))
                .font_weight(FontWeight(700.))
                .text_color(color("--text-muted"))
                .child(label.to_owned()),
        )
        .child(
            div()
                .text_size(px(13.))
                .text_color(color("--text-default"))
                .child(value),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_state_disables_gif_collections_hooks() {
        assert!(!on());
        assert!(!only_show_collections());
        assert!(!show_copy_image_link());
        assert!(!stop_warnings());
    }
}
