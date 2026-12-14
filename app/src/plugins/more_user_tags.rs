//! MoreUserTags (Equicord `src/equicordplugins/moreUserTags`, GPL-3.0-or-later): determines which extra tag
//! (`WEBHOOK`, `OWNER`, `ADMIN`, `STAFF`, `MOD`, `VC MOD`, `CHAT MOD`) applies to a user in a message header, member
//! list, or profile, and whether Discord's `APP` tag is hidden or renamed to `BOT`.

use dc_state::permissions::{
    ADMINISTRATOR, ALL, BAN_MEMBERS, DEAFEN_MEMBERS, KICK_MEMBERS, MANAGE_CHANNELS, MANAGE_GUILD,
    MANAGE_MESSAGES, MANAGE_ROLES, MODERATE_MEMBERS, MOVE_MEMBERS, MUTE_MEMBERS,
    member_channel_permissions,
};
use dc_state::{Channel, Guild, Id};
use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TagKind {
    Webhook,
    Owner,
    Administrator,
    ModeratorStaff,
    Moderator,
    VoiceModerator,
    ChatModerator,
}

impl TagKind {
    pub(crate) const ALL: [TagKind; 7] = [
        TagKind::Webhook,
        TagKind::Owner,
        TagKind::Administrator,
        TagKind::ModeratorStaff,
        TagKind::Moderator,
        TagKind::VoiceModerator,
        TagKind::ChatModerator,
    ];

    pub(crate) fn name(self) -> &'static str {
        match self {
            TagKind::Webhook => "WEBHOOK",
            TagKind::Owner => "OWNER",
            TagKind::Administrator => "ADMINISTRATOR",
            TagKind::ModeratorStaff => "MODERATOR_STAFF",
            TagKind::Moderator => "MODERATOR",
            TagKind::VoiceModerator => "VOICE_MODERATOR",
            TagKind::ChatModerator => "CHAT_MODERATOR",
        }
    }

    pub(crate) fn default_display(self) -> &'static str {
        match self {
            TagKind::Webhook => "Webhook",
            TagKind::Owner => "Owner",
            TagKind::Administrator => "Admin",
            TagKind::ModeratorStaff => "Staff",
            TagKind::Moderator => "Mod",
            TagKind::VoiceModerator => "VC Mod",
            TagKind::ChatModerator => "Chat Mod",
        }
    }

    pub(crate) fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.name() == name)
    }

    fn matches(self, is_webhook: bool, is_owner: bool, perms: u64) -> bool {
        match self {
            TagKind::Webhook => is_webhook,
            TagKind::Owner => is_owner,
            TagKind::Administrator => perms & ADMINISTRATOR != 0,
            TagKind::ModeratorStaff => perms & (MANAGE_GUILD | MANAGE_CHANNELS | MANAGE_ROLES) != 0,
            TagKind::Moderator => perms & (MANAGE_MESSAGES | KICK_MEMBERS | BAN_MEMBERS) != 0,
            TagKind::VoiceModerator => perms & (MOVE_MEMBERS | MUTE_MEMBERS | DEAFEN_MEMBERS) != 0,
            TagKind::ChatModerator => perms & MODERATE_MEMBERS != 0,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TagConfig {
    pub text: String,
    pub show_in_chat: bool,
    pub show_in_not_chat: bool,
}

impl TagConfig {
    fn default_for(kind: TagKind) -> Self {
        Self {
            text: kind.default_display().to_owned(),
            show_in_chat: true,
            show_in_not_chat: true,
        }
    }

    fn shown(&self, is_chat: bool) -> bool {
        if is_chat {
            self.show_in_chat
        } else {
            self.show_in_not_chat
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Settings {
    pub dont_show_for_bots: bool,
    pub dont_show_bot_tag: bool,
    pub show_webhook_tag_fully: bool,
    pub no_apps_allowed: bool,
    pub tags: [TagConfig; 7],
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            dont_show_for_bots: false,
            dont_show_bot_tag: false,
            show_webhook_tag_fully: false,
            no_apps_allowed: false,
            tags: TagKind::ALL.map(TagConfig::default_for),
        }
    }
}

impl Settings {
    pub(crate) fn tag_config(&self, kind: TagKind) -> &TagConfig {
        let index = TagKind::ALL
            .iter()
            .position(|known| *known == kind)
            .unwrap_or(0);
        &self.tags[index]
    }

    pub(crate) fn parse_tag_settings(&mut self, value: &Value) {
        let Some(arr) = value.as_array() else {
            return;
        };
        for item in arr {
            let Some(obj) = item.as_object() else {
                continue;
            };
            let Some(kind) = obj
                .get("tag")
                .and_then(Value::as_str)
                .and_then(TagKind::from_name)
            else {
                continue;
            };
            let index = TagKind::ALL
                .iter()
                .position(|known| *known == kind)
                .unwrap_or(0);
            let cfg = &mut self.tags[index];
            if let Some(text) = obj.get("text").and_then(Value::as_str) {
                cfg.text = text.to_owned();
            }
            if let Some(chat) = obj.get("showInChat").and_then(Value::as_bool) {
                cfg.show_in_chat = chat;
            }
            if let Some(not_chat) = obj.get("showInNotChat").and_then(Value::as_bool) {
                cfg.show_in_not_chat = not_chat;
            }
        }
    }
}

/// Guild-level permissions for `user` without channel overwrites (used on profiles when no channel of that guild
/// is open).
pub(crate) fn member_guild_permissions(guild: &Guild, user: Id, roles: &[Id]) -> u64 {
    if guild.owner_id == Some(user) {
        return ALL;
    }
    let mut total = guild.role_permissions.get(&guild.id).copied().unwrap_or(0);
    for role in roles {
        total |= guild.role_permissions.get(role).copied().unwrap_or(0);
    }
    if total & ADMINISTRATOR != 0 {
        ALL
    } else {
        total
    }
}

/// Computes `member`'s permissions in `guild` and optional `channel`, matching `computePermissions`.
pub(crate) fn permissions_for(
    guild: Option<&Guild>,
    channel: Option<&Channel>,
    user: Id,
    roles: &[Id],
) -> u64 {
    let Some(guild) = guild else {
        return 0;
    };
    match channel {
        Some(channel) => member_channel_permissions(guild, channel, user, roles),
        None => member_guild_permissions(guild, user, roles),
    }
}

/// Inputs required to decide a user's tag (`getTag`).
pub(crate) struct TagQuery<'a> {
    pub user_id: Id,
    pub bot: bool,
    pub non_user_bot: bool,
    pub is_chat: bool,
    pub is_webhook_message: bool,
    pub is_followed_message: bool,
    pub guild: Option<&'a Guild>,
    pub channel: Option<&'a Channel>,
    pub roles: &'a [Id],
}

/// Returns the uppercased tag text to render for `query`, or `None` if no extra tag applies.
pub(crate) fn resolve_tag(settings: &Settings, query: &TagQuery<'_>) -> Option<String> {
    if query.is_chat && query.user_id == 1 {
        return None;
    }
    if query.bot && settings.dont_show_for_bots {
        return None;
    }
    if query.channel.is_none() && query.guild.is_none() {
        return None;
    }
    let is_webhook = query.is_webhook_message
        && query.non_user_bot
        && (!query.is_followed_message || settings.show_webhook_tag_fully);
    let is_owner = query
        .guild
        .is_some_and(|guild| guild.owner_id == Some(query.user_id));
    let owner_hidden = is_owner && !settings.tag_config(TagKind::Owner).shown(query.is_chat);
    let perms = permissions_for(query.guild, query.channel, query.user_id, query.roles);

    for kind in TagKind::ALL {
        let cfg = settings.tag_config(kind);
        if !cfg.shown(query.is_chat) {
            continue;
        }
        if kind != TagKind::Webhook && owner_hidden {
            continue;
        }
        if kind.matches(is_webhook, is_owner, perms) {
            let label = if cfg.text.is_empty() {
                kind.default_display()
            } else {
                cfg.text.as_str()
            };
            return Some(label.to_uppercase());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use dc_state::permissions::Overwrite;
    use serde_json::json;

    fn sample_guild() -> Guild {
        let mut guild = Guild {
            id: 100,
            owner_id: Some(10),
            ..Guild::default()
        };
        guild.role_permissions.insert(100, 0);
        guild.role_permissions.insert(200, ADMINISTRATOR);
        guild.role_permissions.insert(201, MANAGE_GUILD);
        guild.role_permissions.insert(202, MANAGE_MESSAGES);
        guild.role_permissions.insert(203, MOVE_MEMBERS);
        guild.role_permissions.insert(204, MODERATE_MEMBERS);
        guild
    }

    fn sample_channel(overwrites: Vec<Overwrite>) -> Channel {
        Channel {
            id: 50,
            name: "general".to_owned(),
            kind: dc_state::ChannelKind::Text,
            position: 0,
            parent_id: None,
            last_message_id: None,
            overwrites,
            user_limit: 0,
            bitrate: 64_000,
            video_quality_mode: 1,
            rtc_region: None,
            topic: None,
            rate_limit_per_user: 0,
            flags: 0,
            nsfw: false,
            default_auto_archive_duration: None,
            available_tags: Vec::new(),
            default_sort_order: None,
            default_forum_layout: 0,
            default_reaction_emoji: None,
            linked_lobby_application_id: None,
            application_id: None,
            member_list_id: None,
        }
    }

    #[test]
    fn resolves_tags_in_priority_order_with_channel_overwrites() {
        let guild = sample_guild();
        let channel = sample_channel(vec![Overwrite {
            id: 30,
            kind: 1,
            allow: KICK_MEMBERS,
            deny: 0,
        }]);
        let settings = Settings::default();
        let ask = |user_id, roles: &[Id], is_webhook, is_followed| {
            resolve_tag(
                &settings,
                &TagQuery {
                    user_id,
                    bot: is_webhook,
                    non_user_bot: is_webhook,
                    is_chat: true,
                    is_webhook_message: is_webhook,
                    is_followed_message: is_followed,
                    guild: Some(&guild),
                    channel: Some(&channel),
                    roles,
                },
            )
        };
        assert_eq!(ask(99, &[], true, false).as_deref(), Some("WEBHOOK"));
        // Followed announcement webhook is hidden unless showWebhookTagFully is on.
        assert_eq!(ask(99, &[], true, true), None);
        assert_eq!(ask(10, &[], false, false).as_deref(), Some("OWNER"));
        assert_eq!(ask(11, &[200, 201], false, false).as_deref(), Some("ADMIN"));
        assert_eq!(ask(12, &[201, 202], false, false).as_deref(), Some("STAFF"));
        assert_eq!(ask(13, &[202], false, false).as_deref(), Some("MOD"));
        assert_eq!(ask(14, &[203], false, false).as_deref(), Some("VC MOD"));
        assert_eq!(ask(15, &[204], false, false).as_deref(), Some("CHAT MOD"));
        assert_eq!(ask(30, &[], false, false).as_deref(), Some("MOD"));
        assert_eq!(ask(16, &[], false, false), None);
    }

    #[test]
    fn hiding_owner_tag_suppresses_lower_permission_tags_for_owner() {
        let guild = sample_guild();
        let channel = sample_channel(Vec::new());
        let mut settings = Settings::default();
        settings.parse_tag_settings(&json!([
            {"tag": "OWNER", "text": "Boss", "showInChat": false, "showInNotChat": true},
            {"tag": "ADMINISTRATOR", "text": "Root", "showInChat": true, "showInNotChat": true}
        ]));
        let chat = resolve_tag(
            &settings,
            &TagQuery {
                user_id: 10,
                bot: false,
                non_user_bot: false,
                is_chat: true,
                is_webhook_message: false,
                is_followed_message: false,
                guild: Some(&guild),
                channel: Some(&channel),
                roles: &[200],
            },
        );
        assert_eq!(chat, None);
        let member_list = resolve_tag(
            &settings,
            &TagQuery {
                user_id: 10,
                bot: false,
                non_user_bot: false,
                is_chat: false,
                is_webhook_message: false,
                is_followed_message: false,
                guild: Some(&guild),
                channel: Some(&channel),
                roles: &[200],
            },
        );
        assert_eq!(member_list.as_deref(), Some("BOSS"));
    }

    #[test]
    fn bot_flags_and_webhook_full_setting_follow_original() {
        let guild = sample_guild();
        let channel = sample_channel(Vec::new());
        let mut settings = Settings {
            show_webhook_tag_fully: true,
            ..Settings::default()
        };
        assert_eq!(
            resolve_tag(
                &settings,
                &TagQuery {
                    user_id: 99,
                    bot: true,
                    non_user_bot: true,
                    is_chat: true,
                    is_webhook_message: true,
                    is_followed_message: true,
                    guild: Some(&guild),
                    channel: Some(&channel),
                    roles: &[],
                }
            )
            .as_deref(),
            Some("WEBHOOK")
        );
        settings.dont_show_for_bots = true;
        assert_eq!(
            resolve_tag(
                &settings,
                &TagQuery {
                    user_id: 77,
                    bot: true,
                    non_user_bot: false,
                    is_chat: true,
                    is_webhook_message: false,
                    is_followed_message: false,
                    guild: Some(&guild),
                    channel: Some(&channel),
                    roles: &[200],
                }
            ),
            None
        );
    }
}
