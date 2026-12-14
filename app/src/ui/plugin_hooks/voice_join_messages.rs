//! VoiceJoinMessages (`src/equicordplugins/voiceJoinMessages`, GPL-3.0-or-later):
//! adds local ephemeral DM notices when allowed friends join visible voice channels.

use super::super::Root;
use crate::plugins::State;
use crate::plugins::voice_join_messages::{build_join_message, friend_allowed, message_flags};
use dc_state::Id;
use serde_json::Value;

const ID: &str = "VoiceJoinMessages";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Settings {
    pub friend_dms: bool,
    pub show_members: bool,
    pub show_member_count: bool,
    pub notify_self_channel: bool,
    pub silent: bool,
    pub allowed_friends: String,
    pub ignored_friends: String,
    pub ignore_blocked: bool,
}

pub(super) fn read_in(state: &State) -> Option<Settings> {
    if !state.is_on(ID) {
        return None;
    }
    let flag = |k| state.value(ID, k) == Value::Bool(true);
    let text = |k| state.value(ID, k).as_str().unwrap_or_default().to_owned();
    Some(Settings {
        friend_dms: flag("friendDirectMessages"),
        show_members: flag("friendDirectMessagesShowMembers"),
        show_member_count: flag("friendDirectMessagesShowMemberCount"),
        notify_self_channel: flag("friendDirectMessagesSelf"),
        silent: flag("friendDirectMessagesSilent"),
        allowed_friends: text("allowedFriends"),
        ignored_friends: text("ignoredFriends"),
        ignore_blocked: flag("ignoreBlockedUsers"),
    })
}

impl Root {
    pub(in crate::ui) fn voice_join_messages_on_state(
        &mut self,
        user_id: Id,
        old_channel: Option<Id>,
        new_channel: Option<Id>,
        guild_id: Option<Id>,
    ) {
        if crate::plugins::bypassed() {
            return;
        }
        let Some(cfg) = crate::plugins::with(read_in) else {
            return;
        };
        if !cfg.friend_dms || old_channel.is_some() || new_channel.is_none() {
            return;
        }
        let Some(channel_id) = new_channel else {
            return;
        };
        let me_id = self.stores.current_user.as_ref().map(|u| u.id);
        if Some(user_id) == me_id {
            return;
        }
        let is_friend = self.stores.relationships.get(&user_id) == Some(&1);
        let is_blocked = self.stores.relationships.get(&user_id) == Some(&2);
        if !friend_allowed(
            user_id,
            is_friend,
            is_blocked,
            cfg.ignore_blocked,
            &cfg.allowed_friends,
            &cfg.ignored_friends,
        ) {
            return;
        }
        if !cfg.notify_self_channel && self.call.as_ref().is_some_and(|c| c.channel == channel_id) {
            return;
        }
        // Check channel visibility in server if guild channel.
        if let Some(gid) = guild_id
            && gid != 0
            && let Some(guild) = self.stores.guild(gid)
            && let Some(ch) = guild.channels.iter().find(|c| c.id == channel_id)
            && !self.can_in_channel(ch, dc_state::permissions::VIEW_CHANNEL)
        {
            return;
        }
        let Some(dm_id) = self
            .stores
            .private_channels
            .iter()
            .find(|dm| dm.kind == 1 && dm.recipients == [user_id])
            .map(|dm| dm.id)
        else {
            return;
        };
        let Some(author) = self.stores.users.get(&user_id).cloned() else {
            return;
        };

        let others: Vec<Id> = self
            .stores
            .voice_members(guild_id.unwrap_or(0), channel_id)
            .into_iter()
            .map(|s| s.user_id)
            .filter(|&id| id != user_id)
            .collect();
        let content =
            build_join_message(channel_id, &others, cfg.show_members, cfg.show_member_count);
        let now_ms = chrono::Utc::now().timestamp_millis().max(0) as u64;
        let synthetic_id = dc_state::read_state::snowflake_at(now_ms);
        let flags = message_flags(cfg.silent);
        let msg = dc_state::Message {
            id: synthetic_id,
            channel_id: dm_id,
            state: dc_state::MessageState::Sent,
            author,
            content,
            edited: false,
            edited_at: None,
            referenced: None,
            attachments: Vec::new(),
            embeds: Vec::new(),
            reactions: Vec::new(),
            timestamp: chrono::Utc::now(),
            kind: 0,
            flags,
            webhook_id: None,
            application_id: None,
            mentions: 0,
            mention_roles: 0,
            mention_everyone: false,
            mention_user_ids: Vec::new(),
            mention_role_ids: Vec::new(),
            blocked: false,
            ignored: false,
            forwarded: None,
            pinned: false,
            reference_id: None,
            reference_channel_id: None,
            reference_guild_id: None,
            sticker_items: Vec::new(),
            extra: dc_state::message_kinds::MessageExtra::default(),
            nonce: None,
        };
        self.stores.receive_message(msg);
        if self.channel == Some(dm_id) {
            self.rebuild_rows();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_state_and_settings_follow_voice_join_messages() {
        assert_eq!(read_in(&State::default()), None);
        let mut state = State::default();
        state.set_enabled(ID, true);
        let s = read_in(&state).expect("defaults");
        assert!(s.friend_dms);
        assert!(s.show_members);
        assert!(!s.show_member_count);
        assert!(!s.notify_self_channel);
        assert!(!s.silent);
        assert!(s.ignore_blocked);
    }
}
