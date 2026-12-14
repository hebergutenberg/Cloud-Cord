//! ClientSideBlock (Equicord `src/equicordplugins/clientSideBlock`, GPL-3.0-or-later):
//! locally hides configured users (and optionally Discord-blocked users) across messages, replies, members, and VC rows.

use super::super::Root;
use super::super::context_menu::{Act, Entry, Row, Target};
use crate::plugins::State;
use dc_state::member_list::Row as MemberRow;
use dc_state::{Id, Message};
use serde_json::Value;

const ID: &str = "ClientSideBlock";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::ui) enum BlockedReplyDisplay {
    DisplayText,
    HideReply,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Settings {
    pub hide_vc: bool,
    pub users_to_block: Vec<Id>,
    pub hide_blocked_users: bool,
    pub hide_blocked_messages: bool,
    pub hide_empty_roles: bool,
    pub blocked_reply_display: BlockedReplyDisplay,
    pub guild_blacklist: Vec<Id>,
    pub guild_whitelist: Vec<Id>,
}

pub(super) fn parse_id_list(raw: &str) -> Vec<Id> {
    raw.split(|c: char| c == ',' || c.is_whitespace())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .filter_map(|s| s.parse::<Id>().ok())
        .collect()
}

pub(super) fn read_in(state: &State) -> Option<Settings> {
    if !state.is_on(ID) {
        return None;
    }
    let flag = |key| state.value(ID, key) == Value::Bool(true);
    let reply_raw = state
        .value(ID, "blockedReplyDisplay")
        .as_str()
        .unwrap_or("displayText")
        .to_owned();
    let blocked_reply_display = if reply_raw == "hideReply" {
        BlockedReplyDisplay::HideReply
    } else {
        BlockedReplyDisplay::DisplayText
    };
    Some(Settings {
        hide_vc: flag("hideVc"),
        users_to_block: parse_id_list(state.value(ID, "usersToBlock").as_str().unwrap_or_default()),
        hide_blocked_users: state.value(ID, "hideBlockedUsers") != Value::Bool(false),
        hide_blocked_messages: state.value(ID, "hideBlockedMessages") != Value::Bool(false),
        hide_empty_roles: state.value(ID, "hideEmptyRoles") != Value::Bool(false),
        blocked_reply_display,
        guild_blacklist: parse_id_list(
            state
                .value(ID, "guildBlackList")
                .as_str()
                .unwrap_or_default(),
        ),
        guild_whitelist: parse_id_list(
            state
                .value(ID, "guildWhiteList")
                .as_str()
                .unwrap_or_default(),
        ),
    })
}

fn current() -> Option<Settings> {
    if crate::plugins::bypassed() {
        return None;
    }
    crate::plugins::with(read_in)
}

pub(super) fn is_guild_exempt(guild: Option<Id>, settings: &Settings) -> bool {
    let Some(gid) = guild else {
        return false;
    };
    if settings.guild_blacklist.contains(&gid) {
        return true;
    }
    !settings.guild_whitelist.is_empty() && !settings.guild_whitelist.contains(&gid)
}

pub(super) fn should_hide_user_with(
    settings: &Settings,
    user: Id,
    is_discord_blocked: bool,
    guild: Option<Id>,
) -> bool {
    if is_guild_exempt(guild, settings) {
        return false;
    }
    (settings.hide_blocked_users && is_discord_blocked) || settings.users_to_block.contains(&user)
}

impl Root {
    fn csb_hides_user(&self, settings: &Settings, user: Id, guild: Option<Id>) -> bool {
        let me = self.stores.current_user.as_ref().map(|u| u.id);
        if me == Some(user) {
            return false;
        }
        should_hide_user_with(settings, user, self.is_blocked(user), guild)
    }

    /// Whether `ClientSideBlock` hides all blocked messages cleanly in `guild`.
    pub(in crate::ui) fn client_side_block_hides_messages_on(&self, guild: Option<Id>) -> bool {
        current().is_some_and(|s| s.hide_blocked_messages && !is_guild_exempt(guild, &s))
    }

    /// Whether `message` in `guild` should be omitted completely from the message list.
    pub(in crate::ui) fn client_side_block_hides_message(
        &self,
        message: &Message,
        guild: Option<Id>,
    ) -> bool {
        let Some(settings) = current() else {
            return false;
        };
        if !settings.hide_blocked_messages {
            return false;
        }
        let hidden = self.csb_hides_user(&settings, message.author.id, guild);
        if hidden {
            crate::plugins::note(ID);
        }
        hidden
    }

    /// How a reply to `author` in `guild` should render when `ClientSideBlock` hides `author`.
    pub(in crate::ui) fn client_side_block_reply_display(
        &self,
        author: Id,
        guild: Option<Id>,
    ) -> Option<BlockedReplyDisplay> {
        let settings = current()?;
        if !self.csb_hides_user(&settings, author, guild) {
            return None;
        }
        crate::plugins::note(ID);
        Some(settings.blocked_reply_display)
    }

    /// Whether a voice channel containing `members` should be hidden from the channel list.
    pub(in crate::ui) fn client_side_block_hides_vc(&self, guild: Id, members: &[Id]) -> bool {
        let Some(settings) = current() else {
            return false;
        };
        if !settings.hide_vc {
            return false;
        }
        let hidden = members
            .iter()
            .any(|&uid| self.csb_hides_user(&settings, uid, Some(guild)));
        if hidden {
            crate::plugins::note(ID);
        }
        hidden
    }

    /// Whether an individual voice participant `user` in `guild` should be hidden.
    pub(in crate::ui) fn client_side_block_hides_voice_member(&self, user: Id, guild: Id) -> bool {
        let Some(settings) = current() else {
            return false;
        };
        let hidden = self.csb_hides_user(&settings, user, Some(guild));
        if hidden {
            crate::plugins::note(ID);
        }
        hidden
    }

    /// Returns visible member list row indices after hiding blocked users and empty role groups.
    pub(in crate::ui) fn client_side_block_member_indices(
        &self,
        rows: &dc_state::member_list::SparseRows,
        guild: Option<Id>,
    ) -> Option<Vec<usize>> {
        let settings = current()?;
        if is_guild_exempt(guild, &settings) {
            return None;
        }
        let mut kept: Vec<usize> = Vec::with_capacity(rows.len());
        let mut pending_group: Option<usize> = None;
        let mut any_dropped = false;
        for (idx, row) in rows.iter().enumerate() {
            match row {
                MemberRow::Group { .. } => {
                    if !settings.hide_empty_roles
                        && let Some(prev) = pending_group.take()
                    {
                        kept.push(prev);
                    }
                    pending_group = Some(idx);
                }
                MemberRow::Member { user, .. } => {
                    if self.csb_hides_user(&settings, user.id, guild) {
                        any_dropped = true;
                        continue;
                    }
                    if let Some(group_idx) = pending_group.take() {
                        kept.push(group_idx);
                    }
                    kept.push(idx);
                }
                _ => {
                    if let Some(group_idx) = pending_group.take() {
                        kept.push(group_idx);
                    }
                    kept.push(idx);
                }
            }
        }
        if !settings.hide_empty_roles
            && let Some(group_idx) = pending_group
        {
            kept.push(group_idx);
        } else if pending_group.is_some() {
            any_dropped = true;
        }
        if any_dropped {
            crate::plugins::note(ID);
        }
        Some(kept)
    }

    /// Context menu label when `ClientSideBlock` is enabled and `user` is not self.
    pub(super) fn client_side_block_menu_label(&self, user: Id) -> Option<&'static str> {
        let settings = current()?;
        let me = self.stores.current_user.as_ref().map(|u| u.id);
        if me == Some(user) {
            return None;
        }
        Some(if settings.users_to_block.contains(&user) {
            "Unblock Locally"
        } else {
            "Block Locally"
        })
    }

    /// Appends "Block Locally" / "Unblock Locally" onto user and DM context menus cleanly.
    pub(in crate::ui) fn with_client_side_block_row(
        &self,
        mut items: Vec<Entry>,
        target: Target,
    ) -> Vec<Entry> {
        let user = match target {
            Target::User { user, .. } | Target::OverlayUser { user, .. } => Some(user),
            Target::Dm(channel) => self
                .stores
                .private_channels
                .iter()
                .find(|ch| ch.id == channel && ch.kind == 1)
                .and_then(|ch| ch.recipients.first().copied()),
            _ => None,
        };
        let Some(label) = user.and_then(|uid| self.client_side_block_menu_label(uid)) else {
            return items;
        };
        crate::plugins::note(ID);
        let row = Row::new(Act::PluginClientSideBlock, label);
        let insert_at = items
            .iter()
            .position(|entry| matches!(entry, Entry::Row(r) if matches!(r.act, Act::Block | Act::CloseDm)))
            .unwrap_or(items.len());
        items.insert(insert_at, Entry::Row(row));
        items
    }

    /// Toggles `target`'s user in `ClientSideBlock.usersToBlock`.
    pub(in crate::ui) fn client_side_block_toggle_target(
        &mut self,
        target: Target,
        cx: &mut gpui::Context<Self>,
    ) {
        let Some(user) = (match target {
            Target::User { user, .. } | Target::OverlayUser { user, .. } => Some(user),
            Target::Dm(channel) => self
                .stores
                .private_channels
                .iter()
                .find(|ch| ch.id == channel && ch.kind == 1)
                .and_then(|ch| ch.recipients.first().copied()),
            _ => None,
        }) else {
            return;
        };
        let mut added = false;
        crate::plugins::update(|state| {
            let mut ids =
                parse_id_list(state.value(ID, "usersToBlock").as_str().unwrap_or_default());
            if ids.contains(&user) {
                ids.retain(|id| *id != user);
            } else {
                ids.push(user);
                added = true;
            }
            let joined = ids
                .into_iter()
                .map(|id| id.to_string())
                .collect::<Vec<_>>()
                .join(", ");
            state.set_value(ID, "usersToBlock", &Value::String(joined));
        });
        crate::plugins::note(ID);
        self.rebuild_rows();
        self.show_success_toast(
            if added {
                "Blocked user locally".to_owned()
            } else {
                "Removed local user block".to_owned()
            },
            cx,
        );
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_state_and_guild_filters_follow_client_side_block() {
        assert!(read_in(&State::default()).is_none());
        let mut state = State::default();
        state.set_enabled(ID, true);
        state.set_value(ID, "usersToBlock", &Value::String("42, 99".to_owned()));
        state.set_value(ID, "guildBlackList", &Value::String("700".to_owned()));
        state.set_value(ID, "guildWhiteList", &Value::String("800".to_owned()));
        let s = read_in(&state).unwrap();

        assert!(should_hide_user_with(&s, 42, false, Some(800)));
        assert!(!should_hide_user_with(&s, 42, false, Some(700)));
        assert!(!should_hide_user_with(&s, 42, false, Some(900)));
        assert!(should_hide_user_with(&s, 123, true, Some(800)));
    }
}
