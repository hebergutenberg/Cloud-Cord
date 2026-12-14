//! CopyStatusUrls (`src/equicordplugins/copyStatusUrls/index.ts`): right-clicking an activity
//! button copies its `button_urls[index]` URL to the clipboard.

use super::super::Root;
use super::super::live_activity::{button_url, metadata_route};
use crate::net::Request;
use crate::plugins::{self, State};
use dc_state::Id;
use gpui::{ClipboardItem, Context};
use serde_json::Value;

const ID: &str = "CopyStatusUrls";
const FETCH_PREFIX: &str = "copy-presence-button:";

pub(in crate::ui) fn on_in(state: &State) -> bool {
    !plugins::bypassed() && state.is_on(ID)
}

pub(in crate::ui) fn on() -> bool {
    plugins::with(on_in)
}

impl Root {
    pub(in crate::ui) fn live_button_right_clicked(
        &mut self,
        user: Id,
        activity: &Value,
        index: usize,
        cx: &mut Context<Self>,
    ) {
        if !on() {
            return;
        }
        if let Some(metadata) = activity["metadata"].as_object().filter(|m| !m.is_empty()) {
            if let Some(url) = button_url(&Value::Object(metadata.clone()), index) {
                cx.write_to_clipboard(ClipboardItem::new_string(url));
                self.show_success_toast("Copied URL".to_owned(), cx);
            } else {
                self.put_app_toast(
                    "Error copying URL, check console for more info".to_owned(),
                    false,
                    cx,
                );
            }
            return;
        }
        let Some(route) = metadata_route(user, activity) else {
            self.put_app_toast(
                "Error copying URL, check console for more info".to_owned(),
                false,
                cx,
            );
            return;
        };
        let cache_key = format!("presence-button:{index}:{route}");
        if let Some(metadata) = self.fetched.get(&cache_key) {
            if let Some(url) = button_url(metadata, index) {
                cx.write_to_clipboard(ClipboardItem::new_string(url));
                self.show_success_toast("Copied URL".to_owned(), cx);
            } else {
                self.put_app_toast(
                    "Error copying URL, check console for more info".to_owned(),
                    false,
                    cx,
                );
            }
            return;
        }
        let _ = self.requests.send(Request::Fetch {
            key: format!("{FETCH_PREFIX}{index}:{route}"),
            route,
        });
    }

    pub(in crate::ui) fn copy_status_url_fetched(
        &mut self,
        key: &str,
        body: Value,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(rest) = key.strip_prefix(FETCH_PREFIX) else {
            return false;
        };
        let mut parts = rest.splitn(2, ':');
        let index = parts.next().and_then(|s| s.parse::<usize>().ok());
        let route = parts.next();
        if let (Some(index), Some(route)) = (index, route) {
            self.fetched
                .insert(format!("presence-button:{index}:{route}"), body.clone());
            if let Some(url) = button_url(&body, index) {
                cx.write_to_clipboard(ClipboardItem::new_string(url));
                self.show_success_toast("Copied URL".to_owned(), cx);
            } else {
                self.put_app_toast(
                    "Error copying URL, check console for more info".to_owned(),
                    false,
                    cx,
                );
            }
        }
        cx.notify();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::plugin_hooks::tests::with_on;

    #[test]
    fn off_state_disables_copy_status_urls() {
        assert!(!on_in(&State::default()));
        assert!(on_in(&with_on(ID)));
    }
}
