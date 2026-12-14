//! VoiceChatUtilities (`src/equicordplugins/voiceChatUtils`, GPL-3.0-or-later):
//! adds Voice Tools to guild voice/stage channel menus to mention, mute, deafen, disconnect, or move all users.

use super::super::Root;
use super::super::context_menu::{Act, Entry, Row, SubRow, Target};
use crate::net::Request;
use crate::plugins::State;
use dc_state::{ChannelKind, Id};
use gpui::Context;
use serde_json::{Value, json};
use std::time::Duration;

const ID: &str = "VoiceChatUtilities";

#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::ui) struct Pacing {
    pub wait_after: usize,
    pub wait_ms: u64,
}

pub(super) fn read_in(state: &State) -> Option<Pacing> {
    if !state.is_on(ID) {
        return None;
    }
    let wait_after = state
        .value(ID, "waitAfter")
        .as_f64()
        .map_or(5, |v| (v.round() as usize).max(1));
    let wait_ms = state
        .value(ID, "waitSeconds")
        .as_f64()
        .map_or(2000, |v| ((v.max(0.1) * 1000.0).round()) as u64);
    Some(Pacing {
        wait_after,
        wait_ms,
    })
}

pub(in crate::ui) fn pacing() -> Option<Pacing> {
    if crate::plugins::bypassed() {
        return None;
    }
    crate::plugins::with(read_in)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::ui) enum BulkOp {
    Mention,
    Disconnect,
    Mute,
    Unmute,
    Deafen,
    Undeafen,
}

pub(in crate::ui) fn bulk_actions_list() -> &'static [(BulkOp, &'static str)] {
    &[
        (BulkOp::Mention, "Mention all Users"),
        (BulkOp::Disconnect, "Disconnect all"),
        (BulkOp::Mute, "Mute all"),
        (BulkOp::Unmute, "Unmute all"),
        (BulkOp::Deafen, "Deafen all"),
        (BulkOp::Undeafen, "Undeafen all"),
    ]
}

impl Root {
    pub(in crate::ui) fn with_voice_chat_utilities_row(
        &self,
        mut items: Vec<Entry>,
        target: Target,
    ) -> Vec<Entry> {
        if pacing().is_none() {
            return items;
        }
        let Target::Channel(channel_id) = target else {
            return items;
        };
        let Some(guild_id) = self.guild_of_channel(channel_id) else {
            return items;
        };
        let Some(known) = self.stores.guild(guild_id) else {
            return items;
        };
        let Some(ch) = known.channels.iter().find(|c| c.id == channel_id) else {
            return items;
        };
        if !matches!(ch.kind, ChannelKind::Voice | ChannelKind::Other(13)) {
            return items;
        }
        if self.stores.voice_members(guild_id, channel_id).is_empty() {
            return items;
        }
        items.push(Entry::Separator);
        items.push(Entry::Row(
            Row::new(Act::PluginVoiceTools, "Voice Tools").caret(),
        ));
        items
    }

    pub(in crate::ui) fn voice_tools_sub_rows(&self, target: Target) -> Vec<SubRow> {
        if pacing().is_none() {
            return Vec::new();
        }
        let Target::Channel(channel_id) = target else {
            return Vec::new();
        };
        let mut rows: Vec<SubRow> = bulk_actions_list()
            .iter()
            .map(|(_, label)| SubRow {
                label: (*label).to_owned(),
                ..SubRow::default()
            })
            .collect();
        if let Some(guild_id) = self.guild_of_channel(channel_id)
            && let Some(guild) = self.stores.guild(guild_id)
        {
            for ch in &guild.channels {
                if matches!(ch.kind, ChannelKind::Voice | ChannelKind::Other(13))
                    && ch.id != channel_id
                {
                    rows.push(SubRow {
                        label: format!("Move all -> {}", ch.name),
                        ..SubRow::default()
                    });
                }
            }
        }
        rows
    }

    pub(in crate::ui) fn voice_tools_run(
        &mut self,
        target: Target,
        index: usize,
        cx: &mut Context<Self>,
    ) {
        let Some(cfg) = pacing() else {
            return;
        };
        let Target::Channel(channel_id) = target else {
            return;
        };
        let Some(guild_id) = self.guild_of_channel(channel_id) else {
            return;
        };
        let ops = bulk_actions_list();
        if index < ops.len() {
            match ops[index].0 {
                BulkOp::Mention => {
                    let me = self.stores.current_user.as_ref().map(|u| u.id);
                    let mut mentions = Vec::new();
                    for st in self.stores.voice_members(guild_id, channel_id) {
                        if Some(st.user_id) != me {
                            let tag = format!("<@{}>", st.user_id);
                            if !mentions.contains(&tag) {
                                mentions.push(tag);
                            }
                        }
                    }
                    if !mentions.is_empty() {
                        let text = format!("{} ", mentions.join(" "));
                        self.composer
                            .update(cx, |editor, cx| editor.insert(&text, cx));
                        cx.notify();
                    }
                }
                BulkOp::Disconnect => {
                    self.dispatch_voice_patch(
                        guild_id,
                        channel_id,
                        json!({ "channel_id": null }),
                        false,
                        cfg,
                        cx,
                    );
                }
                BulkOp::Mute => {
                    self.dispatch_voice_patch(
                        guild_id,
                        channel_id,
                        json!({ "mute": true }),
                        false,
                        cfg,
                        cx,
                    );
                }
                BulkOp::Unmute => {
                    self.dispatch_voice_patch(
                        guild_id,
                        channel_id,
                        json!({ "mute": false }),
                        false,
                        cfg,
                        cx,
                    );
                }
                BulkOp::Deafen => {
                    self.dispatch_voice_patch(
                        guild_id,
                        channel_id,
                        json!({ "deaf": true }),
                        false,
                        cfg,
                        cx,
                    );
                }
                BulkOp::Undeafen => {
                    self.dispatch_voice_patch(
                        guild_id,
                        channel_id,
                        json!({ "deaf": false }),
                        false,
                        cfg,
                        cx,
                    );
                }
            }
            return;
        }
        let move_idx = index - ops.len();
        let destinations: Vec<Id> = self
            .stores
            .guild(guild_id)
            .map(|guild| {
                guild
                    .channels
                    .iter()
                    .filter(|ch| {
                        matches!(ch.kind, ChannelKind::Voice | ChannelKind::Other(13))
                            && ch.id != channel_id
                    })
                    .map(|ch| ch.id)
                    .collect()
            })
            .unwrap_or_default();
        if let Some(&dest_id) = destinations.get(move_idx) {
            self.dispatch_voice_patch(
                guild_id,
                channel_id,
                json!({ "channel_id": dest_id.to_string() }),
                true,
                cfg,
                cx,
            );
        }
    }

    fn dispatch_voice_patch(
        &mut self,
        guild_id: Id,
        channel_id: Id,
        body: Value,
        include_self: bool,
        cfg: Pacing,
        cx: &mut Context<Self>,
    ) {
        let me = self.stores.current_user.as_ref().map(|u| u.id);
        let users: Vec<Id> = self
            .stores
            .voice_members(guild_id, channel_id)
            .into_iter()
            .filter(|st| include_self || Some(st.user_id) != me)
            .map(|st| st.user_id)
            .collect();
        if users.is_empty() {
            return;
        }
        let requests = self.requests.clone();
        cx.spawn(async move |_, cx| {
            for (i, uid) in users.into_iter().enumerate() {
                let _ = requests.send(Request::Rest {
                    key: None,
                    method: reqwest::Method::PATCH,
                    route: format!("/guilds/{guild_id}/members/{uid}"),
                    body: Some(body.clone()),
                });
                if (i + 1) % cfg.wait_after == 0 {
                    cx.background_executor()
                        .timer(Duration::from_millis(cfg.wait_ms))
                        .await;
                }
            }
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn off_state_and_pacing_settings() {
        let mut state = State::default();
        assert_eq!(read_in(&state), None);
        state.set_enabled(ID, true);
        let cfg = read_in(&state).unwrap();
        assert_eq!(cfg.wait_after, 5);
        assert_eq!(cfg.wait_ms, 2000);

        state.set_value(ID, "waitAfter", &json!(10));
        state.set_value(ID, "waitSeconds", &json!(1.5));
        let updated = read_in(&state).unwrap();
        assert_eq!(updated.wait_after, 10);
        assert_eq!(updated.wait_ms, 1500);
    }
}
