//! ViewRaw (Vencord `src/plugins/viewRaw`, GPL-3.0-or-later):
//! formats a message, channel, DM, or guild into inspectable JSON with optional key sorting and sensitive-field stripping.

use dc_state::{Channel, ChannelKind, Guild, Id, Message, PrivateChannel};
use serde_json::{Map, Value, json};

const SENSITIVE_KEYS: [&str; 6] = [
    "email",
    "phone",
    "mfa_enabled",
    "authenticator_types",
    "token",
    "verified",
];

/// Builds a Discord-API-shaped JSON object for `message`.
pub(crate) fn message_value(message: &Message, guild_id: Option<Id>) -> Value {
    let mut out = Map::new();
    out.insert("id".to_owned(), json!(message.id.to_string()));
    out.insert(
        "channel_id".to_owned(),
        json!(message.channel_id.to_string()),
    );
    if let Some(guild) = guild_id {
        out.insert("guild_id".to_owned(), json!(guild.to_string()));
    }
    out.insert("type".to_owned(), json!(message.kind));
    out.insert("content".to_owned(), json!(message.content));
    out.insert(
        "timestamp".to_owned(),
        json!(message.timestamp.to_rfc3339()),
    );
    out.insert(
        "edited_timestamp".to_owned(),
        match message.edited_at {
            Some(at) => json!(at.to_rfc3339()),
            None => Value::Null,
        },
    );
    out.insert("pinned".to_owned(), json!(message.pinned));
    out.insert("flags".to_owned(), json!(message.flags));
    out.insert("author".to_owned(), message.author.to_cache_value());
    if let Some(webhook) = message.webhook_id {
        out.insert("webhook_id".to_owned(), json!(webhook.to_string()));
    }
    if let Some(application) = message.application_id {
        out.insert("application_id".to_owned(), json!(application.to_string()));
    }
    out.insert(
        "mention_everyone".to_owned(),
        json!(message.mention_everyone),
    );
    out.insert(
        "mentions".to_owned(),
        Value::Array(
            message
                .mention_user_ids
                .iter()
                .map(|id| json!({"id": id.to_string()}))
                .collect(),
        ),
    );
    out.insert(
        "mention_roles".to_owned(),
        Value::Array(
            message
                .mention_role_ids
                .iter()
                .map(|id| json!(id.to_string()))
                .collect(),
        ),
    );
    out.insert(
        "attachments".to_owned(),
        Value::Array(
            message
                .attachments
                .iter()
                .map(|att| {
                    json!({
                        "id": att.id.to_string(),
                        "filename": att.filename,
                        "title": att.title,
                        "url": att.url,
                        "proxy_url": att.proxy_url,
                        "content_type": att.content_type,
                        "width": att.width,
                        "height": att.height,
                        "size": att.size,
                        "flags": att.flags,
                        "description": att.description,
                    })
                })
                .collect(),
        ),
    );
    out.insert(
        "embeds".to_owned(),
        Value::Array(
            message
                .embeds
                .iter()
                .map(|embed| {
                    json!({
                        "type": embed.kind,
                        "url": embed.url,
                        "title": embed.title,
                        "description": embed.description,
                        "color": embed.color,
                        "provider": embed.provider.as_ref().map(|name| json!({
                            "name": name,
                            "url": embed.provider_url,
                        })),
                        "author": embed.author.as_ref().map(|name| json!({
                            "name": name,
                            "url": embed.author_url,
                            "icon_url": embed.author_icon,
                        })),
                        "footer": embed.footer.as_ref().map(|text| json!({
                            "text": text,
                            "icon_url": embed.footer_icon,
                        })),
                    })
                })
                .collect(),
        ),
    );
    out.insert(
        "reactions".to_owned(),
        Value::Array(
            message
                .reactions
                .iter()
                .map(|reaction| {
                    json!({
                        "emoji": {
                            "id": reaction.emoji_id.map(|id| id.to_string()),
                            "name": reaction.name,
                        },
                        "count": reaction.count + reaction.burst_count,
                        "me": reaction.me,
                        "me_burst": reaction.me_burst,
                    })
                })
                .collect(),
        ),
    );
    if !message.sticker_items.is_empty() {
        out.insert(
            "sticker_items".to_owned(),
            Value::Array(
                message
                    .sticker_items
                    .iter()
                    .map(|(id, name, format)| {
                        json!({"id": id.to_string(), "name": name, "format_type": format})
                    })
                    .collect(),
            ),
        );
    }
    if message.reference_id.is_some()
        || message.reference_channel_id.is_some()
        || message.reference_guild_id.is_some()
    {
        out.insert(
            "message_reference".to_owned(),
            json!({
                "message_id": message.reference_id.map(|id| id.to_string()),
                "channel_id": message.reference_channel_id.map(|id| id.to_string()),
                "guild_id": message.reference_guild_id.map(|id| id.to_string()),
            }),
        );
    }
    Value::Object(out)
}

/// Builds a JSON representation of a guild channel.
pub(crate) fn channel_value(channel: &Channel, guild_id: Option<Id>) -> Value {
    let kind = match channel.kind {
        ChannelKind::Text => 0,
        ChannelKind::Voice => 2,
        ChannelKind::Category => 4,
        ChannelKind::Other(other) => other,
    };
    json!({
        "id": channel.id.to_string(),
        "guild_id": guild_id.map(|id| id.to_string()),
        "name": channel.name,
        "type": kind,
        "position": channel.position,
        "parent_id": channel.parent_id.map(|id| id.to_string()),
        "last_message_id": channel.last_message_id.map(|id| id.to_string()),
        "topic": channel.topic,
        "nsfw": channel.nsfw,
        "rate_limit_per_user": channel.rate_limit_per_user,
        "user_limit": channel.user_limit,
        "flags": channel.flags,
        "default_auto_archive_duration": channel.default_auto_archive_duration,
    })
}

/// Builds a JSON representation of a DM or group DM channel.
pub(crate) fn dm_channel_value(channel: &PrivateChannel) -> Value {
    channel.to_cache_value()
}

/// Builds a JSON representation of a guild.
pub(crate) fn guild_value(guild: &Guild) -> Value {
    json!({
        "id": guild.id.to_string(),
        "name": guild.name,
        "icon": guild.icon,
        "banner": guild.banner,
        "splash": guild.splash,
        "description": guild.description,
        "preferred_locale": guild.preferred_locale,
        "verification_level": guild.verification_level,
        "owner_id": guild.owner_id.map(|id| id.to_string()),
        "rules_channel_id": guild.rules_channel_id.map(|id| id.to_string()),
        "joined_at": guild.joined_at,
        "vanity_url_code": guild.vanity_url_code,
        "features": guild.features,
        "premium_tier": guild.premium_tier,
        "premium_subscription_count": guild.premium_subscription_count,
        "channel_count": guild.channels.len(),
        "role_count": guild.roles.len(),
        "emoji_count": guild.emojis.len(),
        "mfa_level": guild.mfa_level,
    })
}

/// Recursively strips sensitive fields (`email`, `phone`, `token`, etc.) from `value`.
pub(crate) fn strip_sensitive(value: Value) -> Value {
    match value {
        Value::Object(map) => Value::Object(
            map.into_iter()
                .filter(|(k, _)| !SENSITIVE_KEYS.contains(&k.as_str()))
                .map(|(k, v)| (k, strip_sensitive(v)))
                .collect(),
        ),
        Value::Array(items) => Value::Array(items.into_iter().map(strip_sensitive).collect()),
        other => other,
    }
}

/// Recursively sorts object keys alphabetically (preserving array order).
pub(crate) fn sort_value_keys(value: Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut entries: Vec<(String, Value)> = map
                .into_iter()
                .map(|(k, v)| (k, sort_value_keys(v)))
                .collect();
            entries.sort_by(|left, right| left.0.cmp(&right.0));
            Value::Object(entries.into_iter().collect())
        }
        Value::Array(items) => Value::Array(items.into_iter().map(sort_value_keys).collect()),
        other => other,
    }
}

/// Applies `strip_sensitive` and `sort_keys`, returning pretty-printed JSON.
pub(crate) fn format_json(value: Value, sort_keys: bool, strip: bool) -> String {
    let cleaned = if strip { strip_sensitive(value) } else { value };
    let ordered = if sort_keys {
        sort_value_keys(cleaned)
    } else {
        cleaned
    };
    serde_json::to_string_pretty(&ordered).unwrap_or_else(|_| ordered.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sorts_keys_and_strips_sensitive_fields_recursively() {
        let raw = json!({
            "zeta": 1,
            "email": "a@b.com",
            "alpha": {
                "phone": "555",
                "keep": "yes"
            }
        });
        let formatted = format_json(raw, true, true);
        assert!(!formatted.contains("email"));
        assert!(!formatted.contains("phone"));
        let alpha_pos = formatted.find("\"alpha\"").expect("alpha");
        let zeta_pos = formatted.find("\"zeta\"").expect("zeta");
        assert!(alpha_pos < zeta_pos);
    }

    #[test]
    fn message_value_preserves_ids_and_content() {
        let payload = json!({
            "id": "123",
            "channel_id": "456",
            "content": "hello raw",
            "timestamp": "2025-01-01T00:00:00Z",
            "author": {"id": "789", "username": "alice"},
            "attachments": [],
            "embeds": [],
            "mentions": [],
            "mention_roles": []
        });
        let message = Message::from_value(&payload).expect("message");
        let json = message_value(&message, Some(999));
        assert_eq!(json["id"], "123");
        assert_eq!(json["guild_id"], "999");
        assert_eq!(json["content"], "hello raw");
    }
}
