//! PingNotifications (Equicord `src/equicordplugins/pingNotifications`, GPL-3.0-or-later):
//! rich in-app / desktop notifications for direct messages, @mentions, and friends messaging in servers.

use super::super::Root;
use super::plugin_notifications::{Action, Notification};
use crate::plugins::State;
use dc_state::Id;
use dc_state::notifications::mentions_user;
use gpui::Context;
use serde_json::Value;

const ID: &str = "PingNotifications";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Settings {
    pub friends: bool,
    pub mentions: bool,
    pub dms: bool,
    pub show_in_active: bool,
    pub ignore_muted: bool,
}

pub(super) fn read_in(state: &State) -> Option<Settings> {
    if !state.is_on(ID) {
        return None;
    }
    let flag = |key| state.value(ID, key) == Value::Bool(true);
    Some(Settings {
        friends: flag("friends"),
        mentions: state.value(ID, "mentions") != Value::Bool(false),
        dms: state.value(ID, "dms") != Value::Bool(false),
        show_in_active: flag("showInActive"),
        ignore_muted: state.value(ID, "ignoreMuted") != Value::Bool(false),
    })
}

fn current() -> Option<Settings> {
    if crate::plugins::bypassed() {
        return None;
    }
    crate::plugins::with(read_in)
}

/// Resolves `<@id>`, `<@!id>`, `<@&role_id>`, and `<#channel_id>` tokens into readable names.
pub(super) fn format_ping_body(
    content: &str,
    user_name: &dyn Fn(Id) -> Option<String>,
    role_name: &dyn Fn(Id) -> Option<String>,
    channel_name: &dyn Fn(Id) -> Option<String>,
) -> String {
    let mut out = String::with_capacity(content.len());
    let mut rest = content;
    while let Some(at) = rest.find('<') {
        out.push_str(&rest[..at]);
        let tail = &rest[at..];
        let Some(close) = tail.find('>') else {
            out.push('<');
            rest = &tail[1..];
            continue;
        };
        let inner = &tail[1..close];
        if let Some(id_str) = inner.strip_prefix("@&")
            && let Ok(role_id) = id_str.parse::<Id>()
        {
            let name = role_name(role_id).unwrap_or_else(|| "unknown-role".to_owned());
            out.push('@');
            out.push_str(&name);
            rest = &tail[close + 1..];
            continue;
        }
        if let Some(id_str) = inner.strip_prefix("@!").or_else(|| inner.strip_prefix('@'))
            && let Ok(user_id) = id_str.parse::<Id>()
        {
            let name = user_name(user_id).unwrap_or_else(|| "unknown-user".to_owned());
            out.push('@');
            out.push_str(&name);
            rest = &tail[close + 1..];
            continue;
        }
        if let Some(id_str) = inner.strip_prefix('#')
            && let Ok(ch_id) = id_str.parse::<Id>()
        {
            let name = channel_name(ch_id).unwrap_or_else(|| "unknown-channel".to_owned());
            out.push('#');
            out.push_str(&name);
            rest = &tail[close + 1..];
            continue;
        }
        out.push('<');
        rest = &tail[1..];
    }
    out.push_str(rest);
    if out.trim().is_empty() {
        "Sent a message".to_owned()
    } else {
        out
    }
}

impl Root {
    /// Evaluates an incoming `MESSAGE_CREATE` payload for `PingNotifications`.
    pub(in crate::ui) fn ping_notifications_dispatch(
        &mut self,
        message: &Value,
        already_native_desktop: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(settings) = current() else {
            return;
        };
        let Some(me) = self.stores.current_user.as_ref().map(|u| u.id) else {
            return;
        };
        let (Some(channel_id), Some(message_id), Some(author_id)) = (
            message["channel_id"]
                .as_str()
                .and_then(|s| s.parse::<Id>().ok()),
            message["id"].as_str().and_then(|s| s.parse::<Id>().ok()),
            message["author"]["id"]
                .as_str()
                .and_then(|s| s.parse::<Id>().ok()),
        ) else {
            return;
        };
        if author_id == me {
            return;
        }
        if !settings.show_in_active && self.channel == Some(channel_id) && self.notification_focused
        {
            return;
        }
        if self.stores.relationships.get(&author_id) == Some(&2)
            || self.stores.is_ignored(author_id)
        {
            return;
        }
        let now = chrono::Utc::now();
        let is_dm = self
            .stores
            .private_channels
            .iter()
            .any(|dm| dm.id == channel_id);
        let guild = if is_dm {
            None
        } else {
            self.stores.guild_of_channel(channel_id)
        };
        if settings.ignore_muted {
            if is_dm && self.stores.guild_settings.channel_muted(0, channel_id, now) {
                return;
            }
            if let Some(guild) = guild {
                let guild_muted = self
                    .stores
                    .guild_settings
                    .guilds
                    .get(&guild.id)
                    .is_some_and(|s| {
                        dc_state::guild_settings::mute_active(s.muted, s.mute_end, now)
                    });
                let channel_muted = self
                    .stores
                    .guild_settings
                    .channel_muted(guild.id, channel_id, now);
                if guild_muted || channel_muted {
                    return;
                }
            }
        }
        let my_roles: &[Id] = guild.map_or(&[], |g| g.my_roles.as_slice());
        let is_mention = mentions_user(message, me, my_roles, false, false);
        let is_friend = self.stores.relationships.get(&author_id) == Some(&1);

        let reason = if is_dm && settings.dms {
            Some("DM")
        } else if is_mention && settings.mentions {
            Some("Mention")
        } else if !is_dm && is_friend && settings.friends {
            Some("Friend")
        } else {
            None
        };
        let Some(kind_label) = reason else {
            return;
        };
        if already_native_desktop && !self.notification_focused {
            return;
        }
        crate::plugins::note(ID);

        let author = dc_state::User::from_value(&message["author"]);
        let author_name = author
            .as_ref()
            .and_then(|u| {
                u.global_name
                    .clone()
                    .filter(|s| !s.is_empty())
                    .or_else(|| Some(u.username.clone()))
            })
            .unwrap_or_else(|| "Someone".to_owned());

        let title = if let Some(guild) = guild {
            let ch_name = guild
                .channels
                .iter()
                .find(|c| c.id == channel_id)
                .map(|c| c.name.as_str())
                .or_else(|| {
                    guild
                        .threads
                        .iter()
                        .find(|t| t.id == channel_id)
                        .map(|t| t.name.as_str())
                })
                .unwrap_or("channel");
            format!("{author_name} in #{} ({})", ch_name, guild.name)
        } else {
            format!("{author_name} ({kind_label})")
        };

        let raw_content = message["content"].as_str().unwrap_or_default();
        let body = format_ping_body(
            raw_content,
            &|uid| {
                self.stores.users.get(&uid).map(|u| {
                    u.global_name
                        .clone()
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| u.username.clone())
                })
            },
            &|rid| guild.and_then(|g| g.roles.get(&rid).cloned()),
            &|cid| {
                self.stores
                    .guilds
                    .iter()
                    .flat_map(|g| g.channels.iter())
                    .find(|c| c.id == cid)
                    .map(|c| c.name.clone())
            },
        );
        let icon = author
            .as_ref()
            .map(|u| super::super::avatar_source(u).1)
            .or_else(|| {
                self.stores
                    .users
                    .get(&author_id)
                    .map(|u| super::super::avatar_source(u).1)
            });
        let focused = self.notification_focused;
        self.plugin_notify(
            Notification {
                title,
                body,
                icon,
                action: Action::JumpTo(channel_id, message_id),
            },
            focused,
            cx,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_state_defaults_and_mention_formatting() {
        assert!(read_in(&State::default()).is_none());
        let mut state = State::default();
        state.set_enabled(ID, true);
        let s = read_in(&state).unwrap();
        assert!(!s.friends);
        assert!(s.mentions);
        assert!(s.dms);
        assert!(!s.show_in_active);
        assert!(s.ignore_muted);

        let formatted = format_ping_body(
            "hey <@10> and <@!10> in <#20> for <@&30>",
            &|id| (id == 10).then(|| "Alice".to_owned()),
            &|id| (id == 30).then(|| "Mods".to_owned()),
            &|id| (id == 20).then(|| "general".to_owned()),
        );
        assert_eq!(formatted, "hey @Alice and @Alice in #general for @Mods");
    }
}
