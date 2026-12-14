//! AddAttachments (`src/plugins/addAttachments/index.tsx`, GPL-3.0-or-later):
//! adds an upload button to the inline message edit box, hover bar, and message context menu.

use super::super::Root;
use crate::net::Request;
use crate::plugins::add_attachments::{can_add_attachments, existing_entries, remaining_slots};
use dc_state::{Id, Message};
use gpui::Context;
use serde_json::Value;

const ID: &str = "AddAttachments";
const KEY: &str = "plugin-add-attachments:";

pub(in crate::ui) fn on() -> bool {
    !crate::plugins::bypassed() && crate::plugin_on!("AddAttachments")
}

impl Root {
    pub(in crate::ui) fn can_add_attachments_to(&self, message: &Message) -> bool {
        if !on() {
            return false;
        }
        let Some(me) = self.stores.current_user.as_ref().map(|u| u.id) else {
            return false;
        };
        let can_send = if let Some(ch) = self.current_channel() {
            self.can_in_channel(
                ch,
                dc_state::permissions::SEND_MESSAGES | dc_state::permissions::ATTACH_FILES,
            )
        } else {
            self.current_dm().is_some()
        };
        can_add_attachments(
            me,
            message.author.id,
            message.kind,
            message.flags,
            message.attachments.len(),
            can_send,
        )
    }

    pub(in crate::ui) fn add_attachments_pick_for(
        &mut self,
        channel: Id,
        message_id: Id,
        cx: &mut Context<Self>,
    ) {
        if !on() {
            return;
        }
        crate::plugins::note(ID);
        let Some(existing) = self
            .stores
            .messages
            .get(&channel)
            .and_then(|list| list.iter().find(|m| m.id == message_id))
            .map(|m| m.attachments.clone())
        else {
            return;
        };
        let slots = remaining_slots(existing.len());
        if slots == 0 {
            self.put_app_toast(
                "You already have the maximum number of attachments (10).".to_owned(),
                false,
                cx,
            );
            return;
        }
        let picked = super::super::native_dialog::open_paths(
            gpui::PathPromptOptions {
                files: true,
                directories: false,
                multiple: true,
                prompt: Some("Add Attachments".into()),
            },
            super::super::native_dialog::ALL_FILTERS,
            cx,
        );
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(mut paths))) = picked.await else {
                return;
            };
            if paths.is_empty() {
                return;
            }
            let _ = this.update(cx, |root, cx| {
                if paths.len() > slots {
                    paths.truncate(slots);
                    root.put_app_toast(
                        format!(
                            "Only added the first {slots} file(s) due to the 10-attachment limit."
                        ),
                        true,
                        cx,
                    );
                }
                let key = format!("{KEY}{channel}:{message_id}");
                let _ = root.requests.send(Request::PluginAddAttachments {
                    key,
                    channel,
                    message: message_id,
                    existing: existing_entries(&existing),
                    paths,
                });
            });
        })
        .detach();
    }

    pub(in crate::ui) fn add_attachments_fetched(
        &mut self,
        key: &str,
        body: &Value,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(rest) = key.strip_prefix(KEY) else {
            return false;
        };
        if body["ok"].as_bool() == Some(true) {
            if let Some((ch_str, _)) = rest.split_once(':')
                && let Ok(ch_id) = ch_str.parse::<Id>()
                && let Some(parsed) = dc_state::Message::from_value(&body["body"])
                && let Some(msgs) = self.stores.messages.get_mut(&ch_id)
                && let Some(slot) = msgs.iter_mut().find(|m| m.id == parsed.id)
            {
                *slot = parsed;
            }
            self.show_success_toast("Attachments added.".to_owned(), cx);
            cx.notify();
        } else {
            let msg = body["message"]
                .as_str()
                .unwrap_or("Failed to add attachments.")
                .to_owned();
            self.put_app_toast(msg, false, cx);
        }
        true
    }
}
