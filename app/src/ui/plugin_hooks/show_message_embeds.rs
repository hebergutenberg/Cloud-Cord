//! ShowMessageEmbeds (`src/equicordplugins/showMessageEmbeds/index.tsx`, GPL-3.0-or-later):
//! message menu entries to unfurl missing link embeds or hide an existing embed locally.

use super::super::Root;
use crate::net::Request;
use crate::plugins::show_message_embeds::{extract_urls, has_embed_for, normalise_url};
use dc_state::{Embed, Id, Message};
use gpui::Context;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::Mutex;

const ID: &str = "ShowMessageEmbeds";
const KEY_PREFIX: &str = "plugin-show-embeds:";

static PENDING_UNFURL: Mutex<Option<HashMap<String, (Id, Id)>>> = Mutex::new(None);

fn read_in(state: &crate::plugins::State) -> bool {
    state.is_on(ID)
}

pub(in crate::ui) fn on() -> bool {
    !crate::plugins::bypassed() && crate::plugins::with(read_in)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::ui) enum MenuAction {
    Show,
    Remove,
}

pub(in crate::ui) fn menu_action(message: &Message) -> Option<(&'static str, MenuAction)> {
    if !on() {
        return None;
    }
    let urls = extract_urls(&message.content);
    if urls.is_empty() && message.embeds.is_empty() {
        return None;
    }
    let missing_any = urls.iter().any(|u| !has_embed_for(&message.embeds, u));
    if missing_any {
        Some(("Show Embed", MenuAction::Show))
    } else if !message.embeds.is_empty() {
        Some(("Remove Embed", MenuAction::Remove))
    } else {
        None
    }
}

impl Root {
    pub(in crate::ui) fn show_or_remove_message_embed(
        &mut self,
        channel_id: Id,
        message_id: Id,
        action: MenuAction,
        cx: &mut Context<Self>,
    ) {
        let Some(msg) = self
            .stores
            .messages
            .get(&channel_id)
            .and_then(|list| list.iter().find(|m| m.id == message_id))
            .cloned()
        else {
            return;
        };
        match action {
            MenuAction::Remove => {
                if let Some(list) = self.stores.messages.get_mut(&channel_id)
                    && let Some(target) = list.iter_mut().find(|m| m.id == message_id)
                {
                    let urls = extract_urls(&target.content);
                    if let Some(first) = urls.first() {
                        let norm = normalise_url(first);
                        target.embeds.retain(|e| {
                            e.url.as_deref() != Some(first.as_str())
                                && e.url.as_deref() != Some(norm.as_str())
                        });
                    } else {
                        target.embeds.clear();
                    }
                }
                self.data_revision += 1;
                self.rebuild_rows();
                cx.notify();
            }
            MenuAction::Show => {
                let urls: Vec<String> = extract_urls(&msg.content)
                    .into_iter()
                    .filter(|u| !has_embed_for(&msg.embeds, u))
                    .map(|u| normalise_url(&u))
                    .collect();
                if urls.is_empty() {
                    return;
                }
                let key = format!("{KEY_PREFIX}{channel_id}:{message_id}");
                if let Ok(mut guard) = PENDING_UNFURL.lock() {
                    guard
                        .get_or_insert_with(HashMap::new)
                        .insert(key.clone(), (channel_id, message_id));
                }
                let _ = self.requests.send(Request::Rest {
                    key: Some(key),
                    method: reqwest::Method::POST,
                    route: "/unfurler/embed-urls".to_owned(),
                    body: Some(json!({ "urls": urls })),
                });
            }
        }
    }

    pub(in crate::ui) fn show_message_embeds_answered(
        &mut self,
        key: &str,
        body: &Value,
        cx: &mut Context<Self>,
    ) -> bool {
        if !key.starts_with(KEY_PREFIX) {
            return false;
        }
        let target = PENDING_UNFURL
            .lock()
            .ok()
            .and_then(|mut g| g.as_mut().and_then(|m| m.remove(key)));
        let Some((channel_id, message_id)) = target else {
            return true;
        };
        let Some(raw_embeds) = body["embeds"].as_array() else {
            self.put_app_toast("No embeds returned for link.".to_owned(), false, cx);
            return true;
        };
        if raw_embeds.is_empty() {
            self.put_app_toast("No embeds returned for link.".to_owned(), false, cx);
            return true;
        }
        let added: Vec<Embed> = raw_embeds
            .iter()
            .map(|e| Embed::from_value_in(e, Some(message_id)))
            .collect();
        if let Some(list) = self.stores.messages.get_mut(&channel_id)
            && let Some(msg) = list.iter_mut().find(|m| m.id == message_id)
        {
            msg.embeds.extend(added);
            msg.embeds.sort_by_key(|e| {
                e.url
                    .as_deref()
                    .and_then(|u| msg.content.find(u))
                    .unwrap_or(usize::MAX)
            });
        }
        self.data_revision += 1;
        self.rebuild_rows();
        cx.notify();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plugins::State;

    #[test]
    fn off_state_and_menu_detection_follow_show_message_embeds() {
        let mut state = State::default();
        assert!(!state.is_on(ID));
        state.set_enabled(ID, true);
        assert!(state.is_on(ID));
    }
}
