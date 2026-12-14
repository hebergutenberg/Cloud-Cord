//! FontLoader UI hooks: Google Fonts search/catalog card, font file download trigger, and font registration
//! (Equicord `src/equicordplugins/fontLoader`, GPL-3.0-or-later).

use super::super::{Root, color, editor_style};
use crate::editor::{Editor, EditorEvent};
use crate::net::Request;
use crate::plugins::font_loader::{
    ID, METADATA_URL, catalog_snapshot, is_family_loaded, last_error, load_cached_faces,
    loading_family, mark_family_loaded, parse_google_metadata, search_catalog, set_catalog,
    set_last_error, set_loading_family,
};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, AppContext as _, Context, Entity, FontWeight, InteractiveElement, IntoElement,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, Window, div, px,
};
use serde_json::Value;
use std::borrow::Cow;
use std::cell::RefCell;

const METADATA_FETCH_KEY: &str = "font-loader:metadata";

thread_local! {
    static SEARCH_EDITOR: RefCell<Option<Entity<Editor>>> = const { RefCell::new(None) };
    static REGISTERED_WINDOWS: RefCell<std::collections::HashSet<String>> = RefCell::new(std::collections::HashSet::new());
}

fn on() -> bool {
    !crate::plugins::bypassed() && crate::plugins::with(|s| s.is_on(ID))
}

fn flag(key: &str) -> bool {
    on() && crate::plugins::with(|s| s.value(ID, key) == Value::Bool(true))
}

fn text(key: &str) -> String {
    crate::plugins::with(|s| s.value(ID, key).as_str().unwrap_or("").to_owned())
}

pub(in crate::ui) fn selected_font() -> String {
    if !on() {
        return String::new();
    }
    text("selectedFont").trim().to_owned()
}

pub(in crate::ui) fn apply_on_code_blocks() -> bool {
    flag("applyOnCodeBlocks")
}

/// Active UI font override (`--font-primary`), if loaded or available in cache.
pub(in crate::ui) fn active_ui_font() -> Option<String> {
    let family = selected_font();
    (!family.is_empty()).then_some(family)
}

/// Active code font override (`--font-code`), from active CSS theme or FontLoader when `applyOnCodeBlocks` is enabled.
pub(crate) fn active_code_font() -> Option<String> {
    if let Some(theme_code) = crate::themes::active_code_font(crate::ui::theme()) {
        return Some(theme_code);
    }
    if apply_on_code_blocks() {
        active_ui_font()
    } else {
        None
    }
}

#[cfg(feature = "capture")]
pub(in crate::ui) fn editors() -> Vec<Entity<Editor>> {
    SEARCH_EDITOR.with(|slot| slot.borrow().iter().cloned().collect())
}

impl Root {
    /// Ensures the active selected Google Font is downloaded, decoded from WOFF2, and registered in GPUI.
    pub(in crate::ui) fn font_loader_ensure_registered(&mut self, window: &mut Window) {
        let family = selected_font();
        if family.is_empty() {
            return;
        }
        let already = REGISTERED_WINDOWS.with(|set| set.borrow().contains(&family));
        if already {
            return;
        }
        let cached = load_cached_faces(&family);
        if !cached.is_empty() {
            let cows: Vec<Cow<'static, [u8]>> = cached.into_iter().map(Cow::Owned).collect();
            let _ = window.text_system().add_fonts(cows);
            mark_family_loaded(&family);
            REGISTERED_WINDOWS.with(|set| {
                set.borrow_mut().insert(family);
            });
            return;
        }
        if loading_family().as_deref() != Some(family.as_str()) {
            set_loading_family(Some(family.clone()));
            let _ = self.requests.send(Request::PluginFontLoad {
                key: format!("font-loader:load:{family}"),
                family,
            });
        }
    }

    pub(in crate::ui) fn font_loader_fetched(
        &mut self,
        key: &str,
        body: &Value,
        cx: &mut Context<Self>,
    ) -> bool {
        if key == METADATA_FETCH_KEY {
            if let Some(b64) = body["b64"].as_str() {
                use base64::Engine as _;
                if let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(b64) {
                    match parse_google_metadata(&bytes) {
                        Ok(entries) => {
                            let n = entries.len();
                            set_catalog(entries);
                            self.show_success_toast(format!("Loaded {n} Google Fonts"), cx);
                        }
                        Err(err) => {
                            set_last_error(Some(err.clone()));
                            self.put_app_toast(err, false, cx);
                        }
                    }
                }
            } else {
                set_last_error(Some("Failed to fetch Google Fonts catalog.".to_owned()));
            }
            cx.notify();
            return true;
        }
        if let Some(family) = key.strip_prefix("font-loader:load:") {
            if body["ok"].as_bool() == Some(true) {
                mark_family_loaded(family);
                self.show_success_toast(format!("Loaded font: {family}"), cx);
            } else {
                let err = body["error"]
                    .as_str()
                    .unwrap_or("Failed to load font from Google Fonts.")
                    .to_owned();
                set_last_error(Some(err.clone()));
                self.put_app_toast(err, false, cx);
            }
            cx.notify();
            return true;
        }
        false
    }

    fn apply_google_font(&mut self, family: &str, cx: &mut Context<Self>) {
        let fam = family.trim().to_owned();
        crate::plugins::update(|s| {
            s.set_value(ID, "selectedFont", &Value::String(fam.clone()));
        });
        REGISTERED_WINDOWS.with(|set| {
            set.borrow_mut().remove(&fam);
        });
        if !fam.is_empty() && load_cached_faces(&fam).is_empty() {
            set_loading_family(Some(fam.clone()));
            let _ = self.requests.send(Request::PluginFontLoad {
                key: format!("font-loader:load:{fam}"),
                family: fam,
            });
        }
        cx.notify();
    }

    pub(in crate::ui) fn font_loader_settings(&self, cx: &mut Context<Self>) -> AnyElement {
        let search_editor = SEARCH_EDITOR.with(|slot| {
            if let Some(ed) = slot.borrow().as_ref() {
                return ed.clone();
            }
            let ed = cx.new(|cx| {
                let mut ed = Editor::new(editor_style(), cx);
                ed.set_single_line(true);
                ed
            });
            ed.update(cx, |ed, _| {
                ed.set_placeholder(
                    "Search Google Fonts (e.g. Inter, JetBrains Mono, Comic Neue)...".to_owned(),
                );
            });
            cx.subscribe(&ed, |this, _, event: &EditorEvent, cx| {
                if matches!(event, EditorEvent::Edited) {
                    cx.notify();
                } else if let EditorEvent::Submit(text) = event {
                    let t = text.trim().to_owned();
                    if !t.is_empty() {
                        this.apply_google_font(&t, cx);
                    }
                }
            })
            .detach();
            *slot.borrow_mut() = Some(ed.clone());
            ed
        });

        let query = search_editor.read(cx).text().to_owned();
        let active = text("selectedFont");
        let results = search_catalog(&query, 18);
        let catalog_len = catalog_snapshot().len();
        let is_loading = loading_family();
        let err = last_error();

        let mut list = div()
            .id("font-loader-list")
            .flex()
            .flex_col()
            .gap(px(4.))
            .max_h(px(240.))
            .overflow_y_scroll();
        if results.is_empty() && !query.trim().is_empty() {
            let typed = query.trim().to_owned();
            let typed_click = typed.clone();
            list = list.child(
                div()
                    .id("font-loader-direct-load")
                    .px(px(10.))
                    .py(px(8.))
                    .rounded(px(6.))
                    .bg(color("--background-mod-subtle"))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(13.))
                            .text_color(color("--text-default"))
                            .child(format!("Load \"{typed}\" directly from Google Fonts")),
                    )
                    .child(
                        super::action_chip("font-loader-load-direct", "Load Font", true, false)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.apply_google_font(&typed_click, cx);
                            })),
                    ),
            );
        }
        for (idx, entry) in results.into_iter().enumerate() {
            let is_selected = active.eq_ignore_ascii_case(&entry.family);
            let loaded =
                is_family_loaded(&entry.family) || !load_cached_faces(&entry.family).is_empty();
            let fam_click = entry.family.clone();
            let status_text = if is_loading.as_deref() == Some(entry.family.as_str()) {
                "Loading...".to_owned()
            } else if is_selected {
                "Active".to_owned()
            } else if loaded {
                "Cached".to_owned()
            } else {
                entry.category.clone()
            };
            list = list.child(
                div()
                    .id(SharedString::from(format!("font-row-{idx}")))
                    .px(px(10.))
                    .py(px(6.))
                    .rounded(px(6.))
                    .cursor_pointer()
                    .bg(color(if is_selected {
                        "--background-mod-strong"
                    } else {
                        "--background-base-lower"
                    }))
                    .hover(|s| s.bg(color("--background-mod-subtle")))
                    .flex()
                    .items_center()
                    .justify_between()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.apply_google_font(&fam_click, cx);
                    }))
                    .child(
                        div()
                            .text_size(px(13.))
                            .font_weight(FontWeight(if is_selected { 600. } else { 500. }))
                            .text_color(color("--text-strong"))
                            .child(entry.family),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(color(if is_selected {
                                "--status-positive"
                            } else {
                                "--text-muted"
                            }))
                            .child(status_text),
                    ),
            );
        }

        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .p(px(10.))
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
                            .text_size(px(13.))
                            .font_weight(FontWeight(600.))
                            .text_color(color("--text-strong"))
                            .child(if active.is_empty() {
                                "Active Font: Default (gg sans)".to_owned()
                            } else {
                                format!("Active Font: {active}")
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(px(6.))
                            .child(
                                super::action_chip(
                                    "font-loader-refresh-catalog",
                                    format!("Sync Catalog ({catalog_len})"),
                                    false,
                                    false,
                                )
                                .on_click(cx.listener(
                                    |this, _, _, cx| {
                                        let _ = this.requests.send(Request::PluginFetchBytes {
                                            key: METADATA_FETCH_KEY.to_owned(),
                                            url: METADATA_URL.to_owned(),
                                        });
                                        this.put_app_toast(
                                            "Fetching Google Fonts catalog...".to_owned(),
                                            false,
                                            cx,
                                        );
                                    },
                                )),
                            )
                            .when(!active.is_empty(), |row| {
                                row.child(
                                    super::action_chip(
                                        "font-loader-reset",
                                        "Reset Default",
                                        false,
                                        false,
                                    )
                                    .on_click(cx.listener(
                                        |this, _, _, cx| {
                                            this.apply_google_font("", cx);
                                        },
                                    )),
                                )
                            }),
                    ),
            )
            .when_some(err, |d, msg| {
                d.child(
                    div()
                        .text_size(px(12.))
                        .text_color(color("--status-danger"))
                        .child(msg),
                )
            })
            .child(
                div()
                    .px(px(10.))
                    .py(px(6.))
                    .rounded(px(6.))
                    .bg(color("--input-background-default"))
                    .border_1()
                    .border_color(color("--input-border-default"))
                    .child(search_editor),
            )
            .child(list)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_state_returns_no_font_override() {
        assert!(!on());
        assert!(active_ui_font().is_none());
        assert!(active_code_font().is_none());
    }
}
