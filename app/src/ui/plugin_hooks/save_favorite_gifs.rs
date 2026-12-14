//! SaveFavoriteGIFs (`src/equicordplugins/saveFavoriteGIFs/index.tsx`, GPL-3.0-or-later):
//! exports favorited GIF URLs to a text file via native save dialog and provides `/savegifs` + `/saveworkinggifs`.

use super::super::Root;
use crate::net::Request;
use crate::plugins::State;
use crate::plugins::save_favorite_gifs::{default_filename, format_gif_urls};
use gpui::{
    AnyElement, Context, IntoElement, ParentElement, StatefulInteractiveElement, Styled, div, px,
};
use serde_json::Value;
use std::cell::RefCell;
use std::collections::BTreeMap;

const ID: &str = "SaveFavoriteGIFs";
const PROBE_PREFIX: &str = "plugin-save-gifs-check:";
const TXT_FILTERS: &[super::super::native_dialog::FileFilter] = &[
    super::super::native_dialog::FileFilter {
        name: "Text files",
        spec: "*.txt",
    },
    super::super::native_dialog::FileFilter {
        name: "All files",
        spec: "*.*",
    },
];

#[derive(Default)]
struct WorkingCheck {
    token: u64,
    pending: BTreeMap<String, String>,
    working: Vec<String>,
}

thread_local! {
    static CHECK: RefCell<WorkingCheck> = RefCell::new(WorkingCheck::default());
}

fn read_in(state: &State) -> Option<bool> {
    if !state.is_on(ID) {
        return None;
    }
    Some(state.value(ID, "showToolboxButton") != Value::Bool(false))
}

pub(in crate::ui) fn show_toolbox_button() -> bool {
    !crate::plugins::bypassed() && crate::plugins::with(read_in) == Some(true)
}

impl Root {
    pub(in crate::ui) fn save_favorite_gifs_export(&mut self, cx: &mut Context<Self>) {
        let favs = self.favorite_gif_list();
        if favs.is_empty() {
            self.put_app_toast("No favorite GIFs to export.".to_owned(), false, cx);
            return;
        }
        let body = format_gif_urls(favs.iter().map(|g| g.url.as_str()));
        self.write_gif_export_file(default_filename(false), body, favs.len(), cx);
    }

    pub(in crate::ui) fn save_working_favorite_gifs_export(&mut self, cx: &mut Context<Self>) {
        let favs = self.favorite_gif_list();
        if favs.is_empty() {
            self.put_app_toast("No favorite GIFs to check.".to_owned(), false, cx);
            return;
        }
        let total = favs.len();
        let token = CHECK.with(|cell| {
            let mut st = cell.borrow_mut();
            st.token = st.token.wrapping_add(1).max(1);
            st.pending.clear();
            st.working.clear();
            for (idx, gif) in favs.iter().enumerate() {
                let probe_key = format!("{PROBE_PREFIX}{}:{idx}", st.token);
                let url_to_check = if gif.src.is_empty() {
                    gif.url.clone()
                } else {
                    gif.src.clone()
                };
                st.pending.insert(probe_key.clone(), gif.url.clone());
                let _ = self.requests.send(Request::PluginProbeUrl {
                    key: probe_key,
                    url: url_to_check,
                });
            }
            st.token
        });
        let _ = token;
        self.put_app_toast(format!("Checking {total} favorite GIFs..."), true, cx);
    }

    pub(in crate::ui) fn save_favorite_gifs_answered(
        &mut self,
        key: &str,
        body: &Value,
        cx: &mut Context<Self>,
    ) -> bool {
        if !key.starts_with(PROBE_PREFIX) {
            return false;
        }
        let ok = body.get("ok").and_then(Value::as_bool).unwrap_or(false);
        let finished = CHECK.with(|cell| {
            let mut st = cell.borrow_mut();
            let orig_url = st.pending.remove(key)?;
            if ok {
                st.working.push(orig_url);
            }
            if st.pending.is_empty() {
                Some(std::mem::take(&mut st.working))
            } else {
                None
            }
        });
        if let Some(urls) = finished {
            if urls.is_empty() {
                self.put_app_toast("No working favorite GIFs found.".to_owned(), false, cx);
            } else {
                let count = urls.len();
                let body = format_gif_urls(urls.iter().map(String::as_str));
                self.write_gif_export_file(default_filename(true), body, count, cx);
            }
        }
        true
    }

    fn write_gif_export_file(
        &mut self,
        suggested: String,
        body: String,
        count: usize,
        cx: &mut Context<Self>,
    ) {
        let directory = crate::storage::home_dir().unwrap_or_default();
        let chosen =
            super::super::native_dialog::save_path(&directory, Some(&suggested), TXT_FILTERS, cx);
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(path))) = chosen.await else {
                return;
            };
            let display = path.display().to_string();
            let result = cx
                .background_executor()
                .spawn(async move {
                    std::fs::write(&path, body.as_bytes()).map_err(|err| err.to_string())
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(()) => this.put_app_toast(
                        format!("Saved {count} GIF URLs to {display}."),
                        true,
                        cx,
                    ),
                    Err(err) => {
                        this.put_app_toast(format!("Failed to save GIFs: {err}"), false, cx)
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(in crate::ui) fn save_favorite_gifs_settings(&self, cx: &mut Context<Self>) -> AnyElement {
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(
                super::action_chip("save-gifs-all", "Export Favorite GIFs (.txt)", true, false)
                    .on_click(cx.listener(|this, _, _, cx| this.save_favorite_gifs_export(cx))),
            )
            .child(
                super::action_chip(
                    "save-gifs-working",
                    "Export Working GIFs (.txt)",
                    false,
                    false,
                )
                .on_click(cx.listener(|this, _, _, cx| this.save_working_favorite_gifs_export(cx))),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn off_state_and_toolbox_switch_follow_save_favorite_gifs() {
        let mut state = State::default();
        assert_eq!(read_in(&state), None);
        state.set_enabled(ID, true);
        assert_eq!(read_in(&state), Some(true));
        state.set_value(ID, "showToolboxButton", &json!(false));
        assert_eq!(read_in(&state), Some(false));
    }
}
