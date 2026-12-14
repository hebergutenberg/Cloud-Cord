//! `UserGuildSettingsStore`: per guild the default notification level and mute, and per channel its overrides.
//! READY's `user_guild_settings.entries`, then `USER_GUILD_SETTINGS_UPDATE` with a whole guild entry.
//! Levels are `message_notifications`: 0 all, 1 mentions only, 2 nothing, 3 inherit (`NULL`).

use crate::Id;
use chrono::{DateTime, Utc};
use serde_json::Value;
use std::collections::HashMap;

pub const ALL_MESSAGES: u64 = 0;
pub const ONLY_MENTIONS: u64 = 1;
pub const NO_MESSAGES: u64 = 2;
pub const INHERIT: u64 = 3;

/// `ChannelNotificationSettingsFlags` (module 355097 `vv`).
pub const NEW_FORUM_THREADS_OFF: u64 = 1 << 13;
pub const NEW_FORUM_THREADS_ON: u64 = 1 << 14;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Override {
    pub flags: u64,
    pub message_notifications: u64,
    pub muted: bool,
    /// `mute_config.end_time`; none means until turned back on.
    pub mute_end: Option<DateTime<Utc>>,
    pub collapsed: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct GuildSettings {
    pub flags: u64,
    pub message_notifications: u64,
    pub muted: bool,
    pub mute_end: Option<DateTime<Utc>>,
    pub channels: HashMap<Id, Override>,
    /// The server menu's Hide Muted Channels.
    pub hide_muted_channels: bool,
    pub suppress_everyone: bool,
    pub suppress_roles: bool,
    /// `NotifyHighlights`: 0 unset, 1 disabled, 2 enabled.
    pub notify_highlights: u64,
    pub mute_scheduled_events: bool,
    pub mobile_push: bool,
}

fn snowflake(value: &Value) -> Option<Id> {
    match value {
        Value::String(text) => text.parse().ok(),
        Value::Number(number) => number.as_u64(),
        _ => None,
    }
}

fn end_time(config: &Value) -> Option<DateTime<Utc>> {
    config["end_time"]
        .as_str()
        .and_then(|time| DateTime::parse_from_rfc3339(time).ok())
        .map(|time| time.with_timezone(&Utc))
}

impl GuildSettings {
    pub fn from_value(entry: &Value) -> Self {
        let channels = entry["channel_overrides"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|channel| {
                Some((
                    snowflake(&channel["channel_id"])?,
                    Override {
                        flags: channel["flags"].as_u64().unwrap_or(0),
                        message_notifications: channel["message_notifications"]
                            .as_u64()
                            .unwrap_or(INHERIT),
                        muted: channel["muted"].as_bool().unwrap_or(false),
                        mute_end: end_time(&channel["mute_config"]),
                        collapsed: channel["collapsed"].as_bool().unwrap_or(false),
                    },
                ))
            })
            .collect();
        Self {
            flags: entry["flags"].as_u64().unwrap_or(0),
            message_notifications: entry["message_notifications"]
                .as_u64()
                .unwrap_or(ALL_MESSAGES),
            muted: entry["muted"].as_bool().unwrap_or(false),
            mute_end: end_time(&entry["mute_config"]),
            channels,
            hide_muted_channels: entry["hide_muted_channels"].as_bool().unwrap_or(false),
            suppress_everyone: entry["suppress_everyone"].as_bool().unwrap_or(false),
            suppress_roles: entry["suppress_roles"].as_bool().unwrap_or(false),
            notify_highlights: entry["notify_highlights"].as_u64().unwrap_or(0),
            mute_scheduled_events: entry["mute_scheduled_events"].as_bool().unwrap_or(false),
            mobile_push: entry["mobile_push"].as_bool().unwrap_or(true),
        }
    }

    /// One field as `PATCH /users/@me/guilds/settings` sends it, applied here.
    pub fn apply(&mut self, field: &str, value: &Value) {
        let flag = value.as_bool().unwrap_or(false);
        match field {
            "muted" => self.muted = flag,
            "message_notifications" => {
                self.message_notifications = value.as_u64().unwrap_or(self.message_notifications)
            }
            "suppress_everyone" => self.suppress_everyone = flag,
            "suppress_roles" => self.suppress_roles = flag,
            "notify_highlights" => self.notify_highlights = value.as_u64().unwrap_or(0),
            "mute_scheduled_events" => self.mute_scheduled_events = flag,
            "mobile_push" => self.mobile_push = flag,
            "hide_muted_channels" => self.hide_muted_channels = flag,
            _ => {}
        }
    }
}

/// A mute holds while it has no end or the end is not yet past (544743 `tG`: `end_time >= now`).
pub fn mute_active(muted: bool, end: Option<DateTime<Utc>>, now: DateTime<Utc>) -> bool {
    muted && end.is_none_or(|end| end >= now)
}

#[derive(Default)]
pub struct GuildSettingsStore {
    pub guilds: HashMap<Id, GuildSettings>,
}

impl GuildSettingsStore {
    pub fn load(&mut self, ready: &Value) {
        for entry in ready["entries"].as_array().into_iter().flatten() {
            self.update(entry);
        }
    }

    pub fn update(&mut self, entry: &Value) {
        if let Some(guild) = if entry.get("guild_id").is_some_and(Value::is_null) {
            Some(0)
        } else {
            snowflake(&entry["guild_id"])
        } {
            self.guilds.insert(guild, GuildSettings::from_value(entry));
        }
    }

    pub fn channel(&self, guild: Id, channel: Id) -> Override {
        self.guilds
            .get(&guild)
            .and_then(|settings| settings.channels.get(&channel))
            .cloned()
            .unwrap_or(Override {
                message_notifications: INHERIT,
                ..Override::default()
            })
    }

    /// The level a channel set to inherit gets: its category's own setting, else the guild's.
    pub fn inherited(&self, guild: Id, category: Option<Id>) -> u64 {
        let from_category = category
            .map(|category| self.channel(guild, category).message_notifications)
            .filter(|level| *level != INHERIT);
        from_category.unwrap_or_else(|| {
            self.guilds
                .get(&guild)
                .map_or(ALL_MESSAGES, |settings| settings.message_notifications)
        })
    }

    /// `resolvedMessageNotifications(channel)`: the channel's own level unless it inherits, then its category's, then
    /// the server's.
    pub fn resolved(&self, guild: Id, channel: Id, category: Option<Id>) -> u64 {
        match self.channel(guild, channel).message_notifications {
            INHERIT => self.inherited(guild, category),
            level => level,
        }
    }

    pub fn channel_muted(&self, guild: Id, channel: Id, now: DateTime<Utc>) -> bool {
        let own = self.channel(guild, channel);
        mute_active(own.muted, own.mute_end, now)
    }

    pub fn is_guild_muted(&self, guild: Id, now: DateTime<Utc>) -> bool {
        self.guilds
            .get(&guild)
            .is_some_and(|settings| mute_active(settings.muted, settings.mute_end, now))
    }

    /// `UserGuildSettingsStore.getNewForumThreadsCreated` (module 543465):
    /// explicit `NEW_FORUM_THREADS_ON` / `NEW_FORUM_THREADS_OFF` override flags win, otherwise
    /// falls back to whether the channel's resolved message notifications are `ALL_MESSAGES`.
    pub fn new_forum_threads_created(&self, guild: Id, channel: Id, category: Option<Id>) -> bool {
        self.new_forum_threads_created_or(guild, channel, category, ALL_MESSAGES)
    }

    /// [`Self::new_forum_threads_created`] for a server whose `default_message_notifications` is `default`: with no
    /// settings saved for the server, `getMessageNotifications` answers the server's default (543465 `W`/`H`).
    pub fn new_forum_threads_created_or(
        &self,
        guild: Id,
        channel: Id,
        category: Option<Id>,
        default: u64,
    ) -> bool {
        let own = self.channel(guild, channel);
        if own.flags & NEW_FORUM_THREADS_ON != 0 {
            return true;
        }
        if own.flags & NEW_FORUM_THREADS_OFF != 0 {
            return false;
        }
        let resolved = Some(own.message_notifications)
            .filter(|level| *level != INHERIT)
            .or_else(|| {
                category
                    .map(|category| self.channel(guild, category).message_notifications)
                    .filter(|level| *level != INHERIT)
            })
            .unwrap_or_else(|| {
                self.guilds
                    .get(&guild)
                    .map_or(default, |settings| settings.message_notifications)
            });
        resolved == ALL_MESSAGES
    }

    /// `setForumThreadsCreated` (module 832712): sets `NEW_FORUM_THREADS_ON` and clears
    /// `NEW_FORUM_THREADS_OFF` when `enabled`, or vice versa.
    pub fn set_new_forum_threads_flags(flags: u64, enabled: bool) -> u64 {
        let (set, clear) = if enabled {
            (NEW_FORUM_THREADS_ON, NEW_FORUM_THREADS_OFF)
        } else {
            (NEW_FORUM_THREADS_OFF, NEW_FORUM_THREADS_ON)
        };
        (flags & !clear) | set
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_the_recorded_update() {
        let mut store = GuildSettingsStore::default();
        store.update(&json!({
            "guild_id": "1", "message_notifications": 0, "muted": false,
            "channel_overrides": [
                {"channel_id": "5", "message_notifications": 1, "muted": true,
                 "mute_config": {"selected_time_window": 900, "end_time": "2026-11-08T01:46:03.459000+00:00"}},
                {"channel_id": "6", "message_notifications": 3, "muted": false, "mute_config": null}
            ]
        }));
        assert_eq!(store.channel(1, 5).message_notifications, 1);
        assert_eq!(store.inherited(1, None), ALL_MESSAGES);
        // `resolvedMessageNotifications`: own level, else the category's, else the server's.
        assert_eq!(store.resolved(1, 5, None), 1);
        assert_eq!(store.resolved(1, 7, None), ALL_MESSAGES);
        assert_eq!(store.resolved(1, 7, Some(5)), 1);
        assert_eq!(store.inherited(1, Some(5)), ONLY_MENTIONS);
        let before = DateTime::parse_from_rfc3339("2026-11-08T01:40:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let after = DateTime::parse_from_rfc3339("2026-11-08T01:50:00Z")
            .unwrap()
            .with_timezone(&Utc);
        assert!(store.channel_muted(1, 5, before));
        assert!(!store.channel_muted(1, 5, after));
        assert!(!store.channel_muted(1, 6, before));
        // The boundary itself still counts as muted.
        let end = DateTime::parse_from_rfc3339("2026-11-08T01:46:03.459+00:00")
            .unwrap()
            .with_timezone(&Utc);
        assert!(store.channel_muted(1, 5, end));
    }

    #[test]
    fn is_guild_muted_checks_indefinite_and_timed_mutes() {
        let mut store = GuildSettingsStore::default();
        let before = DateTime::parse_from_rfc3339("2026-11-08T01:40:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let after = DateTime::parse_from_rfc3339("2026-11-08T01:50:00Z")
            .unwrap()
            .with_timezone(&Utc);
        assert!(!store.is_guild_muted(99, before));

        store.update(&json!({
            "guild_id": "10", "muted": true, "mute_config": null
        }));
        assert!(store.is_guild_muted(10, before));
        assert!(store.is_guild_muted(10, after));

        store.update(&json!({
            "guild_id": "11",
            "muted": true,
            "mute_config": {"selected_time_window": 900, "end_time": "2026-11-08T01:46:03.459000+00:00"}
        }));
        assert!(store.is_guild_muted(11, before));
        assert!(!store.is_guild_muted(11, after));

        store.update(&json!({
            "guild_id": "12", "muted": false, "mute_config": null
        }));
        assert!(!store.is_guild_muted(12, before));
    }

    #[test]
    fn new_forum_threads_created_follows_flags_and_resolved_fallback() {
        let mut store = GuildSettingsStore::default();
        store.update(&json!({
            "guild_id": "1",
            "message_notifications": ALL_MESSAGES,
            "channel_overrides": [
                {"channel_id": "10", "message_notifications": ONLY_MENTIONS, "flags": 0},
                {"channel_id": "11", "message_notifications": NO_MESSAGES, "flags": NEW_FORUM_THREADS_ON},
                {"channel_id": "12", "message_notifications": ALL_MESSAGES, "flags": NEW_FORUM_THREADS_OFF}
            ]
        }));
        // No explicit flag: falls back to resolved level == ALL_MESSAGES.
        assert!(store.new_forum_threads_created(1, 99, None));
        assert!(!store.new_forum_threads_created(1, 10, None));
        // Explicit flags override resolved level.
        assert!(store.new_forum_threads_created(1, 11, None));
        assert!(!store.new_forum_threads_created(1, 12, None));
        // Toggling flags preserves unrelated bits (e.g. OPT_IN_ENABLED = 1 << 12).
        let base = 1u64 << 12;
        let on = GuildSettingsStore::set_new_forum_threads_flags(base | NEW_FORUM_THREADS_OFF, true);
        assert_eq!(on, base | NEW_FORUM_THREADS_ON);
        let off = GuildSettingsStore::set_new_forum_threads_flags(on, false);
        assert_eq!(off, base | NEW_FORUM_THREADS_OFF);
    }

    #[test]
    fn new_forum_threads_created_falls_back_to_the_servers_default_without_settings() {
        let mut store = GuildSettingsStore::default();
        store.update(&json!({
            "guild_id": "1",
            "message_notifications": ONLY_MENTIONS,
            "channel_overrides": [{"channel_id": "5", "message_notifications": ALL_MESSAGES}]
        }));
        // Saved server settings answer before the server's default.
        assert!(!store.new_forum_threads_created_or(1, 10, None, ALL_MESSAGES));
        // A category's own level answers before the server's.
        assert!(store.new_forum_threads_created_or(1, 10, Some(5), ONLY_MENTIONS));
        // Nothing saved for the server: its default decides.
        assert!(!store.new_forum_threads_created_or(2, 10, None, ONLY_MENTIONS));
        assert!(store.new_forum_threads_created_or(2, 10, None, ALL_MESSAGES));
    }
}
