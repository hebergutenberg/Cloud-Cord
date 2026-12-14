//! WaitForSlot (`src/equicordplugins/waitForSlot`, GPL-3.0-or-later):
//! offers a queue for full voice channels and notifies or auto-joins when a slot opens.

use super::super::Root;
use super::super::context_menu::{Act, Entry, Row, Target};
use super::plugin_notifications::NoticeAction;
use crate::plugins::State;
use dc_state::{ChannelKind, Id, permissions};
use gpui::Context;
use serde_json::Value;
use std::sync::{Mutex, OnceLock};

const ID: &str = "WaitForSlot";

static WAITING_CHANNEL: OnceLock<Mutex<Option<(Id, Id)>>> = OnceLock::new();

fn waiting_lock() -> &'static Mutex<Option<(Id, Id)>> {
    WAITING_CHANNEL.get_or_init(|| Mutex::new(None))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::ui) struct Settings {
    pub auto_join: bool,
    pub notification_sound: bool,
}

pub(super) fn read_in(state: &State) -> Option<Settings> {
    if !state.is_on(ID) {
        return None;
    }
    let auto_join = state.value(ID, "autoJoin") == Value::Bool(true);
    let notification_sound = state.value(ID, "notificationSound") != Value::Bool(false);
    Some(Settings {
        auto_join,
        notification_sound,
    })
}

pub(in crate::ui) fn settings() -> Option<Settings> {
    if crate::plugins::bypassed() {
        return None;
    }
    crate::plugins::with(read_in)
}

pub(in crate::ui) fn set_waiting(target: Option<(Id, Id)>) {
    if let Ok(mut guard) = waiting_lock().lock() {
        *guard = target;
    }
}

pub(in crate::ui) fn waiting() -> Option<(Id, Id)> {
    waiting_lock().lock().ok().and_then(|g| *g)
}

impl Root {
    fn channel_is_queueable(&self, guild_id: Id, channel_id: Id) -> Option<(String, bool)> {
        let guild = self.stores.guild(guild_id)?;
        let ch = guild.channels.iter().find(|c| c.id == channel_id)?;
        if ch.kind != ChannelKind::Voice || ch.user_limit == 0 {
            return None;
        }
        let me = self.stores.me()?;
        if permissions::can_in_channel(guild, ch, me, permissions::MOVE_MEMBERS) {
            return None;
        }
        let count = self.stores.voice_members(guild_id, channel_id).len() as u64;
        (count >= ch.user_limit).then(|| {
            let queued = waiting().is_some_and(|(_, cid)| cid == channel_id);
            (ch.name.clone(), queued)
        })
    }

    pub(in crate::ui) fn with_wait_for_slot_row(
        &self,
        mut items: Vec<Entry>,
        target: Target,
    ) -> Vec<Entry> {
        if settings().is_none() {
            return items;
        }
        let Target::Channel(channel_id) = target else {
            return items;
        };
        let Some(guild_id) = self.guild_of_channel(channel_id) else {
            return items;
        };
        let Some((_, is_waiting)) = self.channel_is_queueable(guild_id, channel_id) else {
            return items;
        };
        items.push(Entry::Separator);
        items.push(Entry::Row(Row::new(
            Act::PluginWaitForSlot,
            if is_waiting {
                "Leave Queue"
            } else {
                "Join Queue"
            },
        )));
        items
    }

    pub(in crate::ui) fn wait_for_slot_toggle(&mut self, channel_id: Id, cx: &mut Context<Self>) {
        if let Some(guild_id) = self.guild_of_channel(channel_id) {
            let next = if waiting().is_some_and(|(_, cid)| cid == channel_id) {
                None
            } else {
                Some((guild_id, channel_id))
            };
            set_waiting(next);
            cx.notify();
        }
    }

    /// Prompts to wait when clicking a full voice channel; true if WaitForSlot handled it.
    pub(in crate::ui) fn wait_for_slot_prompt(
        &mut self,
        guild_id: Id,
        channel_id: Id,
        cx: &mut Context<Self>,
    ) -> bool {
        if settings().is_none() {
            return false;
        }
        let Some((name, already_waiting)) = self.channel_is_queueable(guild_id, channel_id) else {
            return false;
        };
        if already_waiting {
            return true;
        }
        let msg = format!("Voice channel #{name} is full. Wait for a slot?");
        if !self.plugin_notice_queued(&msg) {
            self.plugin_notice_with(
                msg,
                "Wait".to_owned(),
                NoticeAction::WaitForSlotWait(guild_id, channel_id),
                cx,
            );
        }
        true
    }

    pub(in crate::ui) fn wait_for_slot_voice_updated(&mut self, cx: &mut Context<Self>) {
        let Some(cfg) = settings() else {
            if waiting().is_some() {
                set_waiting(None);
            }
            return;
        };
        let Some((guild_id, channel_id)) = waiting() else {
            return;
        };
        let Some(guild) = self.stores.guild(guild_id) else {
            set_waiting(None);
            return;
        };
        let Some(ch) = guild.channels.iter().find(|c| c.id == channel_id) else {
            set_waiting(None);
            return;
        };
        if ch.user_limit == 0 {
            set_waiting(None);
            return;
        }
        let count = self.stores.voice_members(guild_id, channel_id).len() as u64;
        if count < ch.user_limit {
            let name = ch.name.clone();
            set_waiting(None);
            if cfg.notification_sound {
                crate::sounds::play_event("user_join");
            }
            if cfg.auto_join {
                self.join_voice_now(guild_id, channel_id, cx);
            } else {
                self.plugin_notice_with(
                    format!("Hey, someone just left #{name} and there's a spot for you now!"),
                    "Join".to_owned(),
                    NoticeAction::WaitForSlotJoin(guild_id, channel_id),
                    cx,
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn off_state_and_settings_govern_wait_for_slot() {
        let mut state = State::default();
        assert_eq!(read_in(&state), None);
        state.set_enabled(ID, true);
        let cfg = read_in(&state).unwrap();
        assert!(!cfg.auto_join);
        assert!(cfg.notification_sound);

        state.set_value(ID, "autoJoin", &json!(true));
        state.set_value(ID, "notificationSound", &json!(false));
        let updated = read_in(&state).unwrap();
        assert!(updated.auto_join);
        assert!(!updated.notification_sound);
    }
}
