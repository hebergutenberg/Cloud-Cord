//! BetterImageEditor UI hooks (`Equicord/src/equicordplugins/betterImageEditor`):
//! picture shelf inside `select_modal` and `crop_modal`, remembered crop/zoom/rotation,
//! saving cropped copies with optional prompt, pinning, recency sort, "Put back the last one",
//! and v2 JSON import/export + settings actions.

use super::super::image_crop::{Crop, Purpose};
use super::super::native_dialog::{FileFilter, open_paths, save_path};
use super::super::tooltip::{Body, Side, Tip};
use super::super::{Root, color, editor_style};
use super::{action_chip, plugin_modal};
use crate::editor::{Editor, EditorEvent};
use crate::plugins::better_image_editor::{
    CropState, Entry, Group, ID, LibraryData, NewPicture, add_picture, blob_path, clear_library,
    cropped_label, current_applied, default_root_dir, export_all_json, extension_for_mime,
    forget_crops, forget_entry, guess_mime, import_all_json, load_library, previous_applied,
    record_applied, save_crop, thumb_path, toggle_pin, touch_entry,
};
use base64::Engine as _;
use gpui::{
    AnyElement, AppContext as _, Context, Entity, FontWeight, InteractiveElement, IntoElement,
    MouseButton, ParentElement, PathPromptOptions, RenderImage, SharedString,
    StatefulInteractiveElement, Styled, div, img, prelude::*, px, rgba,
};
use serde_json::Value;
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

pub(in crate::ui) struct CroppedOutcome<'a> {
    pub entry_id: Option<&'a str>,
    pub entry_group: Group,
    pub file_name: &'a str,
    pub bytes: &'a [u8],
    pub data_uri: &'a str,
    pub crop_state: CropState,
}

static JSON_FILTERS: &[FileFilter] = &[FileFilter {
    name: "Picture Library JSON",
    spec: "*.json",
}];

#[derive(Clone)]
pub(in crate::ui) struct PendingCroppedSave {
    pub kind: String,
    pub bytes: Vec<u8>,
    pub name: String,
    pub from_id: Option<String>,
}

#[derive(Clone)]
pub(in crate::ui) enum ConfirmDialog {
    ForgetFraming,
    ClearLibrary,
    ForgetPicture { id: String, name: String },
    SaveCropped(PendingCroppedSave),
}

struct BieUiState {
    loaded: bool,
    root_dir: Option<PathBuf>,
    lib: LibraryData,
    thumbs: HashMap<String, Option<Arc<RenderImage>>>,
    group: Group,
    search: String,
    active_entry_id: Option<String>,
    /// Last cropped `(kind, id, data_uri)` offered to profile editor pending state.
    offered: Option<(String, String, String)>,
    /// Pending profile change keyed by `"{kind}:{guild_key}"` -> `Option<entry_id>`.
    handed_over: HashMap<String, Option<String>>,
    confirm: Option<ConfirmDialog>,
}

impl Default for BieUiState {
    fn default() -> Self {
        Self {
            loaded: false,
            root_dir: None,
            lib: LibraryData::default(),
            thumbs: HashMap::new(),
            group: Group::Original,
            search: String::new(),
            active_entry_id: None,
            offered: None,
            handed_over: HashMap::new(),
            confirm: None,
        }
    }
}

thread_local! {
    static BIE: RefCell<BieUiState> = RefCell::new(BieUiState::default());
    static SEARCH_EDITOR: RefCell<Option<Entity<Editor>>> = const { RefCell::new(None) };
}

pub(in crate::ui) fn on() -> bool {
    !crate::plugins::bypassed() && crate::plugins::with(|s| s.is_on(ID))
}

fn library_size() -> usize {
    crate::plugins::with(|s| s.value(ID, "librarySize").as_f64().unwrap_or(24.0))
        .round()
        .clamp(6.0, 100.0) as usize
}

pub(in crate::ui) fn remember_crop_enabled() -> bool {
    on() && crate::plugins::with(|s| s.value(ID, "rememberCrop") != Value::Bool(false))
}

fn save_cropped_enabled() -> bool {
    on() && crate::plugins::with(|s| s.value(ID, "saveCropped") != Value::Bool(false))
}

fn ask_before_saving_cropped() -> bool {
    on() && crate::plugins::with(|s| s.value(ID, "askBeforeSavingCropped") == Value::Bool(true))
}

pub(in crate::ui) fn purpose_kind(purpose: Purpose) -> &'static str {
    match purpose {
        Purpose::ProfileAvatar => "AVATAR",
        Purpose::ProfileBanner => "BANNER",
        Purpose::ServerIcon => "GUILD_ICON",
        Purpose::GuildBanner => "GUILD_BANNER",
        Purpose::HomeHeader => "HOME_HEADER",
        Purpose::GroupIcon => "GROUP_ICON",
    }
}

fn ensure_loaded() {
    BIE.with(|cell| {
        let mut st = cell.borrow_mut();
        if st.loaded {
            return;
        }
        st.loaded = true;
        st.root_dir = default_root_dir();
        if let Some(ref dir) = st.root_dir {
            st.lib = load_library(dir);
        }
    });
}

fn thumb_image_for(id: &str) -> Option<Arc<RenderImage>> {
    ensure_loaded();
    BIE.with(|cell| {
        let mut st = cell.borrow_mut();
        if let Some(cached) = st.thumbs.get(id) {
            return cached.clone();
        }
        let dir = st.root_dir.clone()?;
        let bytes = std::fs::read(thumb_path(&dir, id)).ok()?;
        let img = image::load_from_memory(&bytes).ok()?;
        let w = img.width().max(1);
        let h = img.height().max(1);
        let mut bgra = img.into_rgba8().into_raw();
        for px in bgra.as_chunks_mut::<4>().0 {
            px.swap(0, 2);
        }
        let frame = image::Frame::new(image::RgbaImage::from_raw(w, h, bgra)?);
        let arc = Some(Arc::new(RenderImage::new(vec![frame])));
        st.thumbs.insert(id.to_owned(), arc.clone());
        arc
    })
}

fn ensure_search_editor(cx: &mut Context<Root>) -> Entity<Editor> {
    SEARCH_EDITOR.with(|cell| {
        cell.borrow_mut()
            .get_or_insert_with(|| {
                let ed = cx.new(|cx| {
                    let mut e = Editor::new(editor_style(), cx);
                    e.set_single_line(true);
                    e.set_placeholder("Search...".to_owned());
                    e
                });
                cx.subscribe(&ed, |_, entity, event: &EditorEvent, cx| {
                    if matches!(event, EditorEvent::Edited) {
                        let q = entity.read(cx).text().to_owned();
                        BIE.with(|b| b.borrow_mut().search = q);
                        cx.notify();
                    }
                })
                .detach();
                ed
            })
            .clone()
    })
}

#[cfg(feature = "capture")]
pub(in crate::ui) fn editors() -> Vec<Entity<Editor>> {
    SEARCH_EDITOR.with(|c| c.borrow().iter().cloned().collect())
}

impl Root {
    pub(in crate::ui) fn better_image_editor_on_open_crop(
        &self,
        purpose: Purpose,
        bytes: &[u8],
        file_name: &str,
        preset_entry: Option<(String, Group, Option<CropState>)>,
    ) -> (Option<String>, Group, Option<CropState>) {
        if !on() {
            return (None, Group::Original, None);
        }
        if let Some((id, group, crop)) = preset_entry {
            return (Some(id), group, crop.filter(|_| remember_crop_enabled()));
        }
        ensure_loaded();
        let kind = purpose_kind(purpose);
        let limit = library_size();
        BIE.with(|cell| {
            let mut st = cell.borrow_mut();
            let Some(dir) = st.root_dir.clone() else {
                return (None, Group::Original, None);
            };
            let mime = guess_mime(file_name, bytes);
            if let Ok(entry) = add_picture(
                &dir,
                &mut st.lib,
                NewPicture {
                    bytes,
                    name: file_name,
                    mime: Some(mime),
                    kind,
                    group: Group::Original,
                    limit,
                    from_id: None,
                },
            ) {
                st.active_entry_id = Some(entry.id.clone());
                st.group = Group::Original;
                (
                    Some(entry.id),
                    Group::Original,
                    entry.crop.filter(|_| remember_crop_enabled()),
                )
            } else {
                (None, Group::Original, None)
            }
        })
    }

    pub(in crate::ui) fn better_image_editor_on_cropped(
        &mut self,
        purpose: Purpose,
        outcome: CroppedOutcome<'_>,
        cx: &mut Context<Self>,
    ) {
        let CroppedOutcome {
            entry_id,
            entry_group,
            file_name,
            bytes: cropped_bytes,
            data_uri,
            crop_state,
        } = outcome;
        if !on() {
            return;
        }
        ensure_loaded();
        let kind = purpose_kind(purpose);
        let limit = library_size();
        let mut ask_save: Option<PendingCroppedSave> = None;

        BIE.with(|cell| {
            let mut st = cell.borrow_mut();
            let Some(dir) = st.root_dir.clone() else {
                return;
            };
            if let Some(id) = entry_id {
                st.offered = Some((kind.to_owned(), id.to_owned(), data_uri.to_owned()));
                if remember_crop_enabled() {
                    save_crop(&dir, &mut st.lib, id, crop_state);
                }
            }
            if save_cropped_enabled() && entry_group != Group::Cropped {
                let mime = guess_mime(file_name, cropped_bytes);
                let ext = extension_for_mime(Some(mime));
                let stem = PathBuf::from(file_name)
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .filter(|s| !s.is_empty())
                    .unwrap_or("picture")
                    .to_owned();
                let cropped_name = format!("{stem} (cropped).{ext}");
                if ask_before_saving_cropped() {
                    ask_save = Some(PendingCroppedSave {
                        kind: kind.to_owned(),
                        bytes: cropped_bytes.to_vec(),
                        name: cropped_name,
                        from_id: entry_id.map(str::to_owned),
                    });
                } else {
                    let _ = add_picture(
                        &dir,
                        &mut st.lib,
                        NewPicture {
                            bytes: cropped_bytes,
                            name: &cropped_name,
                            mime: Some(mime),
                            kind,
                            group: Group::Cropped,
                            limit,
                            from_id: entry_id,
                        },
                    );
                }
            }
        });

        if let Some(pending) = ask_save {
            BIE.with(|c| c.borrow_mut().confirm = Some(ConfirmDialog::SaveCropped(pending)));
            cx.notify();
        }
    }

    pub(in crate::ui) fn better_image_editor_note_pending(
        &self,
        kind: &str,
        guild_key: &str,
        image_uri: Option<&str>,
    ) {
        if !on() {
            return;
        }
        let key = format!("{kind}:{guild_key}");
        BIE.with(|cell| {
            let mut st = cell.borrow_mut();
            match image_uri {
                None => {
                    st.handed_over.remove(&key);
                }
                Some(uri) => {
                    let matched = st
                        .offered
                        .as_ref()
                        .filter(|(okind, _, ouri)| okind == kind && ouri == uri)
                        .map(|(_, id, _)| id.clone());
                    st.handed_over.insert(key, matched);
                }
            }
        });
    }

    pub(in crate::ui) fn better_image_editor_profile_saved(&self, guild_id: Option<u64>) {
        if !on() {
            return;
        }
        ensure_loaded();
        let target_guild = guild_id.map(|id| id.to_string()).unwrap_or_default();
        BIE.with(|cell| {
            let mut st = cell.borrow_mut();
            let dir = match st.root_dir.clone() {
                Some(d) => d,
                None => return,
            };
            let keys: Vec<String> = st.handed_over.keys().cloned().collect();
            for key in keys {
                let Some((kind, guild)) = key.split_once(':') else {
                    continue;
                };
                if guild != target_guild {
                    continue;
                }
                if let Some(entry_opt) = st.handed_over.remove(&key)
                    && guild.is_empty()
                {
                    record_applied(&dir, &mut st.lib, kind, entry_opt.as_deref());
                }
            }
        });
    }

    pub(in crate::ui) fn better_image_editor_profile_discarded(&self) {
        BIE.with(|cell| {
            let mut st = cell.borrow_mut();
            st.handed_over.clear();
            st.offered = None;
        });
    }

    pub(in crate::ui) fn better_image_editor_pick_entry(
        &mut self,
        purpose: Purpose,
        entry: &Entry,
        from_crop_modal: bool,
        cx: &mut Context<Self>,
    ) {
        ensure_loaded();
        let bytes = BIE.with(|cell| {
            let mut st = cell.borrow_mut();
            let dir = st.root_dir.clone()?;
            let raw = std::fs::read(blob_path(&dir, &entry.id)).ok()?;
            touch_entry(&dir, &mut st.lib, &entry.id);
            st.active_entry_id = Some(entry.id.clone());
            Some(raw)
        });
        let Some(bytes) = bytes else {
            self.put_app_toast("That picture is missing".to_owned(), false, cx);
            return;
        };

        if entry.group == Group::Cropped && !from_crop_modal {
            let mime = guess_mime(&entry.name, &bytes);
            if let Ok(decoded) = image::load_from_memory(&bytes) {
                let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
                let uri = format!("data:{mime};base64,{b64}");
                BIE.with(|c| {
                    c.borrow_mut().offered =
                        Some((entry.kind.clone(), entry.id.clone(), uri.clone()));
                });
                let gpui_img = Arc::new(gpui::Image::from_bytes(
                    match mime {
                        "image/jpeg" => gpui::ImageFormat::Jpeg,
                        "image/gif" => gpui::ImageFormat::Gif,
                        "image/webp" => gpui::ImageFormat::Webp,
                        _ => gpui::ImageFormat::Png,
                    },
                    bytes,
                ));
                let _ = decoded;
                self.image_crop.select = None;
                self.better_image_editor_apply_cropped_direct(
                    purpose,
                    &entry.name,
                    uri,
                    gpui_img,
                    cx,
                );
                cx.notify();
                return;
            }
        }

        let crop_opt = entry.crop.filter(|_| remember_crop_enabled());
        self.open_crop_with_bie(
            purpose,
            bytes,
            entry.name.clone(),
            Some((entry.id.clone(), entry.group, crop_opt)),
            cx,
        );
    }

    pub(in crate::ui) fn better_image_editor_take_bytes(
        &mut self,
        purpose: Purpose,
        name: String,
        bytes: Vec<u8>,
        cx: &mut Context<Self>,
    ) {
        if let Some(refused) = self.crop_file_refused_public(purpose, bytes.len(), cx) {
            self.put_app_toast(refused, false, cx);
            return;
        }
        ensure_loaded();
        let kind = purpose_kind(purpose);
        let limit = library_size();
        let mime = guess_mime(&name, &bytes);
        let preset = BIE.with(|cell| {
            let mut st = cell.borrow_mut();
            let dir = st.root_dir.clone()?;
            add_picture(
                &dir,
                &mut st.lib,
                NewPicture {
                    bytes: &bytes,
                    name: &name,
                    mime: Some(mime),
                    kind,
                    group: Group::Original,
                    limit,
                    from_id: None,
                },
            )
            .ok()
            .map(|e| {
                st.active_entry_id = Some(e.id.clone());
                st.group = Group::Original;
                (
                    e.id,
                    Group::Original,
                    e.crop.filter(|_| remember_crop_enabled()),
                )
            })
        });
        self.open_crop_with_bie(purpose, bytes, name, preset, cx);
    }

    pub(in crate::ui) fn better_image_editor_shelf(
        &self,
        purpose: Purpose,
        active_id: Option<&str>,
        from_crop_modal: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !on() {
            return None;
        }
        ensure_loaded();
        let kind = purpose_kind(purpose);
        let (group, mut entries, worn_id, prev_applied, search) = BIE.with(|cell| {
            let st = cell.borrow();
            let filtered: Vec<Entry> = st
                .lib
                .entries
                .iter()
                .filter(|e| e.kind == kind && e.group == st.group)
                .cloned()
                .collect();
            (
                st.group,
                filtered,
                current_applied(&st.lib, kind),
                if from_crop_modal {
                    None
                } else {
                    previous_applied(&st.lib, kind)
                },
                st.search.clone(),
            )
        });
        entries.sort_by(|a, b| {
            b.pinned
                .cmp(&a.pinned)
                .then_with(|| b.used.unwrap_or(b.added).cmp(&a.used.unwrap_or(a.added)))
        });
        let q = search.trim().to_ascii_lowercase();
        let total = entries.len();
        let shown: Vec<Entry> = if q.is_empty() {
            entries
        } else {
            entries
                .into_iter()
                .filter(|e| e.name.to_ascii_lowercase().contains(&q))
                .collect()
        };

        let cropped_tab_label = cropped_label(kind);
        let search_ed = (total > 8).then(|| ensure_search_editor(cx));
        let strip_children: Vec<AnyElement> = shown
            .into_iter()
            .map(|entry| {
                let thumb = thumb_image_for(&entry.id);
                let is_active = active_id == Some(entry.id.as_str());
                let is_worn = worn_id.as_deref() == Some(entry.id.as_str());
                let is_pinned = entry.pinned;
                let entry_pick = entry.clone();
                let entry_pin = entry.clone();
                let entry_del = entry.clone();
                let tip_label = if is_worn {
                    format!("{}\nYou are wearing this", entry.name)
                } else {
                    entry.name.clone()
                };
                div()
                    .id(SharedString::from(format!("bie-tile-{}", entry.id)))
                    .relative()
                    .w(px(58.))
                    .h(px(58.))
                    .flex_none()
                    .rounded(px(8.))
                    .overflow_hidden()
                    .bg(color("--background-base-low"))
                    .border_2()
                    .border_color(color(if is_active {
                        "--brand-500"
                    } else if is_worn {
                        "--text-feedback-positive"
                    } else {
                        "--border-subtle"
                    }))
                    .cursor_pointer()
                    .child(
                        self.with_tip(
                            format!("bie-tip-{}", entry.id),
                            Tip::body(Body::Text(tip_label.into()), Side::Top),
                            div()
                                .id(SharedString::from(format!("bie-open-{}", entry.id)))
                                .size_full()
                                .children(thumb.map(|im| img(im).size_full()))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.better_image_editor_pick_entry(
                                        purpose,
                                        &entry_pick,
                                        from_crop_modal,
                                        cx,
                                    );
                                })),
                            cx,
                        ),
                    )
                    .on_mouse_up(
                        MouseButton::Right,
                        cx.listener(move |this, ev: &gpui::MouseUpEvent, _, cx| {
                            cx.stop_propagation();
                            if ev.modifiers.shift {
                                BIE.with(|c| {
                                    let mut st = c.borrow_mut();
                                    if let Some(dir) = st.root_dir.clone() {
                                        forget_entry(&dir, &mut st.lib, &entry_del.id);
                                        st.thumbs.remove(&entry_del.id);
                                    }
                                });
                            } else {
                                BIE.with(|c| {
                                    c.borrow_mut().confirm = Some(ConfirmDialog::ForgetPicture {
                                        id: entry_del.id.clone(),
                                        name: entry_del.name.clone(),
                                    });
                                });
                            }
                            let _ = this;
                            cx.notify();
                        }),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("bie-pin-{}", entry.id)))
                            .absolute()
                            .top(px(2.))
                            .left(px(2.))
                            .px(px(4.))
                            .py(px(1.))
                            .rounded(px(4.))
                            .bg(rgba(if is_pinned { 0x5865_f2ee } else { 0x0000_00aa }))
                            .text_size(px(9.))
                            .font_weight(FontWeight(700.))
                            .text_color(color("--white"))
                            .child(if is_pinned { "PIN" } else { "Pin" })
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.stop_propagation();
                                BIE.with(|c| {
                                    let mut st = c.borrow_mut();
                                    if let Some(dir) = st.root_dir.clone() {
                                        toggle_pin(&dir, &mut st.lib, &entry_pin.id);
                                    }
                                });
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("bie-rm-{}", entry.id)))
                            .absolute()
                            .top(px(2.))
                            .right(px(2.))
                            .size(px(16.))
                            .rounded(px(4.))
                            .bg(rgba(0x0000_00bb))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(10.))
                            .text_color(color("--white"))
                            .child("x")
                            .on_click(cx.listener(move |_, ev: &gpui::ClickEvent, _, cx| {
                                cx.stop_propagation();
                                if ev.modifiers().shift {
                                    BIE.with(|c| {
                                        let mut st = c.borrow_mut();
                                        if let Some(dir) = st.root_dir.clone() {
                                            forget_entry(&dir, &mut st.lib, &entry.id);
                                            st.thumbs.remove(&entry.id);
                                        }
                                    });
                                } else {
                                    BIE.with(|c| {
                                        c.borrow_mut().confirm =
                                            Some(ConfirmDialog::ForgetPicture {
                                                id: entry.id.clone(),
                                                name: entry.name.clone(),
                                            });
                                    });
                                }
                                cx.notify();
                            })),
                    )
                    .into_any_element()
            })
            .collect();

        Some(
            div()
                .mt(px(8.))
                .p(px(10.))
                .rounded(px(8.))
                .bg(color("--background-base-low"))
                .border_1()
                .border_color(color("--border-subtle"))
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(6.))
                        .child(
                            action_chip(
                                "bie-tab-orig",
                                "Originals",
                                group == Group::Original,
                                false,
                            )
                            .on_click(cx.listener(|_, _, _, cx| {
                                BIE.with(|c| c.borrow_mut().group = Group::Original);
                                cx.notify();
                            })),
                        )
                        .child(
                            action_chip(
                                "bie-tab-crop",
                                cropped_tab_label,
                                group == Group::Cropped,
                                false,
                            )
                            .on_click(cx.listener(|_, _, _, cx| {
                                BIE.with(|c| c.borrow_mut().group = Group::Cropped);
                                cx.notify();
                            })),
                        )
                        .children(prev_applied.map(|prev| {
                            action_chip("bie-put-back", "Put back last", false, false).on_click(
                                cx.listener(move |this, _, _, cx| {
                                    this.better_image_editor_pick_entry(purpose, &prev, false, cx);
                                }),
                            )
                        })),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.))
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(color("--text-muted"))
                                .child(if q.is_empty() {
                                    format!("{total} kept")
                                } else {
                                    format!("{} of {total}", strip_children.len())
                                }),
                        )
                        .when_some(search_ed, |d, ed| {
                            d.child(
                                div()
                                    .w(px(150.))
                                    .h(px(26.))
                                    .px(px(8.))
                                    .rounded(px(4.))
                                    .bg(color("--input-background-default"))
                                    .border_1()
                                    .border_color(color("--border-subtle"))
                                    .flex()
                                    .items_center()
                                    .child(ed),
                            )
                        }),
                )
                .child(if strip_children.is_empty() {
                    div()
                        .py(px(10.))
                        .text_size(px(12.))
                        .text_color(color("--text-muted"))
                        .child(if total > 0 {
                            "Nothing here matches that"
                        } else if group == Group::Original {
                            "Pictures you pick, paste or drop land here"
                        } else {
                            "Pictures you crop land here"
                        })
                        .into_any_element()
                } else {
                    div()
                        .w_full()
                        .flex()
                        .flex_wrap()
                        .gap(px(6.))
                        .children(strip_children)
                        .into_any_element()
                })
                .into_any_element(),
        )
    }

    pub(in crate::ui) fn better_image_editor_select_shelf(
        &self,
        purpose: Purpose,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        self.better_image_editor_shelf(purpose, None, false, cx)
    }

    pub(in crate::ui) fn better_image_editor_crop_shelf(
        &self,
        crop: &Crop,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        self.better_image_editor_shelf(crop.purpose, crop.bie_entry_id.as_deref(), true, cx)
    }

    pub(in crate::ui) fn better_image_editor_settings(&self, cx: &mut Context<Self>) -> AnyElement {
        let on_now = on();
        div()
            .p(px(12.))
            .rounded(px(8.))
            .bg(color("--background-surface-high"))
            .border_1()
            .border_color(color("--border-subtle"))
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .child(
                action_chip(
                    "bie-forget-framing",
                    "Forget remembered framing",
                    false,
                    !on_now,
                )
                .on_click(cx.listener(|_, _, _, cx| {
                    BIE.with(|c| c.borrow_mut().confirm = Some(ConfirmDialog::ForgetFraming));
                    cx.notify();
                })),
            )
            .child(
                action_chip("bie-export-lib", "Export library", false, !on_now).on_click(
                    cx.listener(|this, _, _, cx| {
                        ensure_loaded();
                        let json_res = BIE.with(|c| {
                            let st = c.borrow();
                            let dir = st
                                .root_dir
                                .as_ref()
                                .ok_or_else(|| "no data directory".to_owned())?;
                            export_all_json(dir, &st.lib)
                        });
                        match json_res {
                            Ok(payload) => {
                                let dir =
                                    crate::storage::data_dir().unwrap_or_else(std::env::temp_dir);
                                let rx = save_path(&dir, Some("better-image-editor.json"), &[], cx);
                                cx.spawn(async move |this, cx| {
                                    if let Ok(Ok(Some(path))) = rx.await {
                                        let ok = std::fs::write(&path, payload).is_ok();
                                        let _ = this.update(cx, |root, cx| {
                                            root.put_app_toast(
                                                if ok {
                                                    "Exported picture library".to_owned()
                                                } else {
                                                    "Could not export your pictures".to_owned()
                                                },
                                                ok,
                                                cx,
                                            );
                                        });
                                    }
                                })
                                .detach();
                            }
                            Err(_) => {
                                this.put_app_toast(
                                    "Could not export your pictures".to_owned(),
                                    false,
                                    cx,
                                );
                            }
                        }
                    }),
                ),
            )
            .child(
                action_chip("bie-import-lib", "Import library", false, !on_now).on_click(
                    cx.listener(|_, _, _, cx| {
                        let rx = open_paths(
                            PathPromptOptions {
                                files: true,
                                directories: false,
                                multiple: false,
                                prompt: Some("Import BetterImageEditor library".into()),
                            },
                            JSON_FILTERS,
                            cx,
                        );
                        cx.spawn(async move |this, cx| {
                            if let Ok(Ok(Some(paths))) = rx.await
                                && let Some(path) = paths.into_iter().next()
                                && let Ok(raw) = std::fs::read_to_string(&path)
                            {
                                let _ = this.update(cx, |root, cx| {
                                    ensure_loaded();
                                    let limit = library_size();
                                    let res = BIE.with(|c| {
                                        let mut st = c.borrow_mut();
                                        let dir = st
                                            .root_dir
                                            .clone()
                                            .ok_or_else(|| "no data directory".to_owned())?;
                                        import_all_json(&dir, &mut st.lib, &raw, limit)
                                    });
                                    match res {
                                        Ok(n) => root.put_app_toast(
                                            if n > 0 {
                                                format!(
                                                    "Added {n} {}",
                                                    if n == 1 { "picture" } else { "pictures" }
                                                )
                                            } else {
                                                "Nothing new in that file".to_owned()
                                            },
                                            true,
                                            cx,
                                        ),
                                        Err(_) => root.put_app_toast(
                                            "Could not read that file".to_owned(),
                                            false,
                                            cx,
                                        ),
                                    }
                                    cx.notify();
                                });
                            }
                        })
                        .detach();
                    }),
                ),
            )
            .child(
                action_chip("bie-clear-lib", "Clear saved pictures", false, !on_now).on_click(
                    cx.listener(|_, _, _, cx| {
                        BIE.with(|c| c.borrow_mut().confirm = Some(ConfirmDialog::ClearLibrary));
                        cx.notify();
                    }),
                ),
            )
            .into_any_element()
    }

    pub(in crate::ui) fn better_image_editor_dialog(
        &self,
        _window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let confirm = BIE.with(|c| c.borrow().confirm.clone())?;
        let (title, body, confirm_label, cancel_label) = match &confirm {
            ConfirmDialog::ForgetFraming => (
                "Forget every remembered crop?",
                "Your pictures stay. Each one opens unframed from now on, until you crop it again.".to_owned(),
                "Forget",
                "Cancel",
            ),
            ConfirmDialog::ClearLibrary => (
                "Clear saved pictures?",
                "Every picture you have saved here goes, along with the crop remembered for each one. Discord's own archive and your current avatar and banner are not touched.".to_owned(),
                "Clear",
                "Cancel",
            ),
            ConfirmDialog::ForgetPicture { name, .. } => (
                "Remove this picture?",
                format!("{name} goes from your saved pictures, along with the crop remembered for it."),
                "Remove",
                "Cancel",
            ),
            ConfirmDialog::SaveCropped(p) => (
                "Keep the cropped copy?",
                format!("It goes on the {} shelf, next to your originals.", cropped_label(&p.kind).to_ascii_lowercase()),
                "Keep",
                "No thanks",
            ),
        };

        let confirm_act = confirm.clone();
        let card = plugin_modal::shell("bie-confirm-modal", 440.)
            .child(plugin_modal::header(
                title,
                None,
                cx.listener(|_, _, _, cx| {
                    BIE.with(|c| c.borrow_mut().confirm = None);
                    cx.notify();
                }),
            ))
            .child(
                div()
                    .px(px(20.))
                    .pb(px(18.))
                    .text_size(px(14.))
                    .text_color(color("--text-default"))
                    .child(body),
            )
            .child(plugin_modal::footer(vec![
                action_chip("bie-confirm-cancel", cancel_label, false, false)
                    .on_click(cx.listener(|_, _, _, cx| {
                        BIE.with(|c| c.borrow_mut().confirm = None);
                        cx.notify();
                    }))
                    .into_any_element(),
                action_chip("bie-confirm-ok", confirm_label, true, false)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        match &confirm_act {
                            ConfirmDialog::ForgetFraming => {
                                ensure_loaded();
                                let n = BIE.with(|c| {
                                    let mut st = c.borrow_mut();
                                    let Some(dir) = st.root_dir.clone() else {
                                        return 0;
                                    };
                                    forget_crops(&dir, &mut st.lib)
                                });
                                this.put_app_toast(
                                    if n > 0 {
                                        format!(
                                            "Forgot the framing on {n} {}",
                                            if n == 1 { "picture" } else { "pictures" }
                                        )
                                    } else {
                                        "Nothing was framed".to_owned()
                                    },
                                    true,
                                    cx,
                                );
                            }
                            ConfirmDialog::ClearLibrary => {
                                ensure_loaded();
                                BIE.with(|c| {
                                    let mut st = c.borrow_mut();
                                    if let Some(dir) = st.root_dir.clone() {
                                        clear_library(&dir, &mut st.lib);
                                        st.thumbs.clear();
                                    }
                                });
                            }
                            ConfirmDialog::ForgetPicture { id, .. } => {
                                ensure_loaded();
                                BIE.with(|c| {
                                    let mut st = c.borrow_mut();
                                    if let Some(dir) = st.root_dir.clone() {
                                        forget_entry(&dir, &mut st.lib, id);
                                        st.thumbs.remove(id);
                                    }
                                });
                            }
                            ConfirmDialog::SaveCropped(p) => {
                                ensure_loaded();
                                let limit = library_size();
                                let mime = guess_mime(&p.name, &p.bytes);
                                BIE.with(|c| {
                                    let mut st = c.borrow_mut();
                                    if let Some(dir) = st.root_dir.clone() {
                                        let _ = add_picture(
                                            &dir,
                                            &mut st.lib,
                                            NewPicture {
                                                bytes: &p.bytes,
                                                name: &p.name,
                                                mime: Some(mime),
                                                kind: &p.kind,
                                                group: Group::Cropped,
                                                limit,
                                                from_id: p.from_id.as_deref(),
                                            },
                                        );
                                    }
                                });
                            }
                        }
                        BIE.with(|c| c.borrow_mut().confirm = None);
                        cx.notify();
                    }))
                    .into_any_element(),
            ]));

        Some(plugin_modal::backdrop(
            "bie-confirm-backdrop",
            card,
            cx.listener(|_, _, _, cx| {
                BIE.with(|c| c.borrow_mut().confirm = None);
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
    fn settings_defaults_and_reads_match_spec() {
        let mut s = crate::plugins::State::default();
        s.set_enabled(ID, true);
        assert_eq!(s.value(ID, "librarySize").as_f64(), Some(24.0));
        assert_eq!(s.value(ID, "rememberCrop"), Value::Bool(true));
        assert_eq!(s.value(ID, "saveCropped"), Value::Bool(true));
        assert_eq!(s.value(ID, "askBeforeSavingCropped"), Value::Bool(false));
        s.set_value(ID, "librarySize", &json!(48.));
        assert_eq!(s.value(ID, "librarySize").as_f64(), Some(48.0));
    }
}
