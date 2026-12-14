//! Dragify core logic: drag entity parsing, output formatting, invite resolution, and invite caching
//! (Equicord `src/equicordplugins/dragify`, GPL-3.0-or-later).

use serde_json::Value;
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

pub const ID: &str = "Dragify";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DragEntity {
    User(u64),
    Channel { id: u64, guild_id: Option<u64> },
    Guild(u64),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InviteCacheEntry {
    pub code: String,
    pub expires_at_ms: Option<i64>,
    pub max_uses: Option<u32>,
    pub uses: Option<u32>,
}

impl InviteCacheEntry {
    pub fn is_usable(&self, now_ms: i64) -> bool {
        let expired = self.expires_at_ms.is_some_and(|exp| exp <= now_ms);
        let exhausted = self
            .max_uses
            .zip(self.uses)
            .is_some_and(|(max, used)| used >= max);
        !self.code.is_empty() && !expired && !exhausted
    }

    pub fn from_json(value: &Value, now_ms: i64) -> Option<Self> {
        let code = value["code"].as_str()?.trim();
        if code.is_empty() {
            return None;
        }
        let max_uses = value["max_uses"]
            .as_u64()
            .and_then(|v| if v == 0 { None } else { u32::try_from(v).ok() });
        let uses = value["uses"].as_u64().and_then(|v| u32::try_from(v).ok());
        let max_age_secs = value["max_age"].as_i64();
        let expires_at_ms = value["expires_at"]
            .as_str()
            .and_then(parse_iso8601_millis)
            .or_else(|| max_age_secs.filter(|&a| a > 0).map(|a| now_ms + a * 1000));
        Some(Self {
            code: code.to_owned(),
            expires_at_ms,
            max_uses,
            uses,
        })
    }
}

static INVITE_CACHE: LazyLock<Mutex<HashMap<u64, InviteCacheEntry>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

pub fn cached_reusable_invite(guild_id: u64, now_ms: i64) -> Option<String> {
    let mut cache = INVITE_CACHE.lock().ok()?;
    let entry = cache.get(&guild_id)?;
    if entry.max_uses.is_none() && entry.is_usable(now_ms) {
        Some(invite_url(&entry.code))
    } else {
        cache.remove(&guild_id);
        None
    }
}

pub fn store_invite(guild_id: u64, entry: InviteCacheEntry) {
    if let Ok(mut cache) = INVITE_CACHE.lock() {
        cache.insert(guild_id, entry);
    }
}

pub fn pick_reusable_invite(list: &[Value], now_ms: i64) -> Option<InviteCacheEntry> {
    list.iter()
        .filter_map(|item| InviteCacheEntry::from_json(item, now_ms))
        .find(|entry| entry.is_usable(now_ms))
}

#[cfg(test)]
pub fn clear_invite_cache() {
    if let Ok(mut cache) = INVITE_CACHE.lock() {
        cache.clear();
    }
}

pub fn invite_url(code: &str) -> String {
    format!("https://discord.gg/{code}")
}

pub fn format_user_output(user_id: u64, mode: &str) -> String {
    if mode.eq_ignore_ascii_case("id") {
        user_id.to_string()
    } else {
        format!("<@{user_id}>")
    }
}

pub fn format_channel_output(
    channel_id: u64,
    guild_id: Option<u64>,
    is_dm: bool,
    mode: &str,
) -> String {
    if mode.eq_ignore_ascii_case("link") {
        let guild_part = if is_dm {
            "@me".to_owned()
        } else {
            guild_id
                .map(|g| g.to_string())
                .unwrap_or_else(|| "@me".to_owned())
        };
        format!("https://discord.com/channels/{guild_part}/{channel_id}")
    } else {
        format!("<#{channel_id}>")
    }
}

pub fn parse_drag_text(raw: &str) -> Option<DragEntity> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }

    if (trimmed.starts_with('{') || trimmed.starts_with('['))
        && let Ok(val) = serde_json::from_str::<Value>(trimmed)
        && let Some(entity) = parse_json_entity(&val)
    {
        return Some(entity);
    }

    if let Some(id) = parse_wrapped_snowflake(trimmed, "<@!", ">")
        .or_else(|| parse_wrapped_snowflake(trimmed, "<@", ">"))
        && !trimmed.starts_with("<#")
    {
        return Some(DragEntity::User(id));
    }

    if let Some(id) = parse_wrapped_snowflake(trimmed, "<#", ">") {
        return Some(DragEntity::Channel { id, guild_id: None });
    }

    if let Some(rest) = strip_discord_prefix(trimmed) {
        let parts: Vec<&str> = rest.split('/').filter(|s| !s.is_empty()).collect();
        match parts.as_slice() {
            ["users", uid, ..] => {
                if let Some(id) = parse_snowflake(uid) {
                    return Some(DragEntity::User(id));
                }
            }
            ["channels", gid, cid, ..] => {
                if let Some(id) = parse_snowflake(cid) {
                    let guild_id = if *gid == "@me" {
                        None
                    } else {
                        parse_snowflake(gid)
                    };
                    return Some(DragEntity::Channel { id, guild_id });
                }
            }
            _ => {}
        }
    }

    if let Some(id) =
        extract_cdn_id(trimmed, "/avatars/").or_else(|| extract_cdn_id(trimmed, "/users/"))
    {
        return Some(DragEntity::User(id));
    }
    if let Some(id) = extract_cdn_id(trimmed, "/icons/") {
        return Some(DragEntity::Guild(id));
    }
    None
}

fn parse_json_entity(val: &Value) -> Option<DragEntity> {
    let kind = val["kind"]
        .as_str()
        .or_else(|| val["type"].as_str())
        .or_else(|| val["itemType"].as_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let id = val["id"]
        .as_str()
        .or_else(|| val["userId"].as_str())
        .or_else(|| val["channelId"].as_str())
        .or_else(|| val["guildId"].as_str())
        .and_then(parse_snowflake)
        .or_else(|| val["id"].as_u64())
        .or_else(|| val["userId"].as_u64())
        .or_else(|| val["channelId"].as_u64())
        .or_else(|| val["guildId"].as_u64())?;
    let guild_id = val["guildId"]
        .as_str()
        .and_then(parse_snowflake)
        .or_else(|| val["guildId"].as_u64());
    if kind.contains("user") {
        Some(DragEntity::User(id))
    } else if kind.contains("channel") {
        Some(DragEntity::Channel { id, guild_id })
    } else if kind.contains("guild") || kind.contains("server") {
        Some(DragEntity::Guild(id))
    } else {
        None
    }
}

fn parse_wrapped_snowflake(text: &str, prefix: &str, suffix: &str) -> Option<u64> {
    let inner = text.strip_prefix(prefix)?.strip_suffix(suffix)?;
    parse_snowflake(inner)
}

pub fn parse_snowflake(text: &str) -> Option<u64> {
    let clean = text.split(['?', '#', '/']).next()?.trim();
    if (17..=20).contains(&clean.len()) && clean.bytes().all(|b| b.is_ascii_digit()) {
        clean.parse().ok()
    } else {
        None
    }
}

fn strip_discord_prefix(url: &str) -> Option<&str> {
    for prefix in [
        "https://discord.com/",
        "http://discord.com/",
        "https://discordapp.com/",
        "https://ptb.discord.com/",
        "https://canary.discord.com/",
        "discord://-/",
        "discord://",
    ] {
        if let Some(rest) = url.strip_prefix(prefix) {
            return Some(rest);
        }
    }
    None
}

fn extract_cdn_id(url: &str, segment: &str) -> Option<u64> {
    let (_, after) = url.split_once(segment)?;
    parse_snowflake(after.split('/').next()?)
}

fn parse_iso8601_millis(s: &str) -> Option<i64> {
    // Minimal RFC3339 parser (`YYYY-MM-DDTHH:MM:SS` with `Z` or `+00:00`) for invite expiry.
    let s = s.trim();
    if s.len() < 19 {
        return None;
    }
    let year: i64 = s[0..4].parse().ok()?;
    let month: i64 = s[5..7].parse().ok()?;
    let day: i64 = s[8..10].parse().ok()?;
    let hour: i64 = s[11..13].parse().ok()?;
    let min: i64 = s[14..16].parse().ok()?;
    let sec: i64 = s[17..19].parse().ok()?;
    let days = days_from_civil(year, month, day)?;
    Some((days * 86_400 + hour * 3_600 + min * 60 + sec) * 1000)
}

fn days_from_civil(year: i64, month: i64, day: i64) -> Option<i64> {
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let y = year - if month <= 2 { 1 } else { 0 };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let doy = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some(era * 146_097 + doe - 719_468)
}

pub fn now_millis() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn formats_user_and_channel_outputs() {
        assert_eq!(
            format_user_output(123456789012345678, "mention"),
            "<@123456789012345678>"
        );
        assert_eq!(
            format_user_output(123456789012345678, "id"),
            "123456789012345678"
        );
        assert_eq!(
            format_channel_output(
                999999999999999999,
                Some(111111111111111111),
                false,
                "mention"
            ),
            "<#999999999999999999>"
        );
        assert_eq!(
            format_channel_output(999999999999999999, Some(111111111111111111), false, "link"),
            "https://discord.com/channels/111111111111111111/999999999999999999"
        );
        assert_eq!(
            format_channel_output(999999999999999999, None, true, "link"),
            "https://discord.com/channels/@me/999999999999999999"
        );
    }

    #[test]
    fn parses_drag_strings() {
        assert_eq!(
            parse_drag_text("<@!123456789012345678>"),
            Some(DragEntity::User(123456789012345678))
        );
        assert_eq!(
            parse_drag_text("https://discord.com/channels/111111111111111111/222222222222222222"),
            Some(DragEntity::Channel {
                id: 222222222222222222,
                guild_id: Some(111111111111111111),
            })
        );
        assert_eq!(
            parse_drag_text("https://cdn.discordapp.com/icons/333333333333333333/abc.webp"),
            Some(DragEntity::Guild(333333333333333333))
        );
    }

    #[test]
    fn invite_cache_respects_expiry_and_uses() {
        clear_invite_cache();
        let entry = InviteCacheEntry {
            code: "abcXYZ".to_owned(),
            expires_at_ms: Some(5000),
            max_uses: None,
            uses: Some(0),
        };
        store_invite(42, entry);
        assert_eq!(
            cached_reusable_invite(42, 4000).as_deref(),
            Some("https://discord.gg/abcXYZ")
        );
        assert_eq!(cached_reusable_invite(42, 6000), None);

        let exhausted = json!({"code": "usedup", "max_uses": 5, "uses": 5});
        let good = json!({"code": "fresh1", "max_uses": 0, "uses": 2});
        assert_eq!(
            pick_reusable_invite(&[exhausted, good], 1000).map(|i| i.code),
            Some("fresh1".to_owned())
        );
    }
}
