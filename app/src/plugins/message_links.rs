//! MessageLinkEmbeds & MessageLinkTooltip shared URL extraction, ID filtering, and preview helpers
//! (`src/plugins/messageLinkEmbeds/index.tsx`, `src/equicordplugins/messageLinkTooltip/index.tsx`, GPL-3.0-or-later).

use dc_state::Id;
use std::collections::HashSet;

pub(crate) const MAX_EMBEDS: usize = 5;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct MessageLinkRef {
    pub raw_url: String,
    pub guild_id: Option<Id>,
    pub channel_id: Id,
    pub message_id: Id,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ListMode {
    Blacklist,
    Whitelist,
}

impl ListMode {
    pub(crate) fn parse(raw: &str) -> Self {
        match raw {
            "whitelist" => Self::Whitelist,
            _ => Self::Blacklist,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AutomodMode {
    Never,
    Always,
    Prefer,
}

impl AutomodMode {
    pub(crate) fn parse(raw: &str) -> Self {
        match raw {
            "always" => Self::Always,
            "prefer" => Self::Prefer,
            _ => Self::Never,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TooltipDisplay {
    Auto,
    Compact,
    Cozy,
}

impl TooltipDisplay {
    pub(crate) fn parse(raw: &str) -> Self {
        match raw {
            "compact" => Self::Compact,
            "cozy" => Self::Cozy,
            _ => Self::Auto,
        }
    }
}

pub(crate) fn parse_id_list(raw: &str) -> Vec<Id> {
    raw.split(|c: char| !c.is_ascii_digit())
        .filter(|tok| (15..=22).contains(&tok.len()))
        .filter_map(|tok| tok.parse::<Id>().ok())
        .collect()
}

pub(crate) fn allows_ids(
    mode: ListMode,
    ids: &[Id],
    guild: Option<Id>,
    channel: Id,
    author: Id,
) -> bool {
    let matched = ids
        .iter()
        .any(|id| *id == channel || *id == author || guild.is_some_and(|g| g == *id));
    match mode {
        ListMode::Blacklist => !matched,
        ListMode::Whitelist => matched,
    }
}

fn is_snowflake(s: &str) -> bool {
    (17..=20).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit())
}

/// Extracts up to `MAX_EMBEDS` unique Discord message links not suppressed with `<...>` or backticks.
pub(crate) fn extract_message_links(content: &str) -> Vec<MessageLinkRef> {
    let mut out = Vec::new();
    let mut seen: HashSet<(Id, Id)> = HashSet::new();
    let mut in_fenced_code = false;

    for line in content.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") {
            in_fenced_code = !in_fenced_code;
            continue;
        }
        if in_fenced_code {
            continue;
        }

        let bytes = line.as_bytes();
        let mut idx = 0usize;
        let mut in_inline_code = false;
        while idx < bytes.len() {
            if bytes[idx] == b'`' {
                in_inline_code = !in_inline_code;
                idx += 1;
                continue;
            }
            if in_inline_code {
                idx += 1;
                continue;
            }
            let rest = &line[idx..];
            let scheme_len = if rest.starts_with("https://") {
                8
            } else if rest.starts_with("http://") {
                7
            } else {
                0
            };
            if scheme_len > 0 {
                let suppressed = idx > 0 && bytes[idx - 1] == b'<';
                let end = rest
                    .find(|c: char| c.is_whitespace() || c == '>' || c == ')' || c == ']')
                    .unwrap_or(rest.len());
                let candidate = &rest[..end];
                if !suppressed
                    && let Some(parsed) = parse_discord_message_url(candidate)
                    && seen.insert((parsed.channel_id, parsed.message_id))
                {
                    out.push(parsed);
                    if out.len() >= MAX_EMBEDS {
                        return out;
                    }
                }
                idx += end.max(1);
                continue;
            }
            idx += rest.chars().next().map_or(1, char::len_utf8);
        }
    }
    out
}

pub(crate) fn parse_discord_message_url(raw: &str) -> Option<MessageLinkRef> {
    let without_query = raw.split(['?', '#']).next().unwrap_or(raw);
    let after_scheme = without_query
        .strip_prefix("https://")
        .or_else(|| without_query.strip_prefix("http://"))?;
    let (host, path) = after_scheme.split_once('/')?;
    let host_lower = host.to_ascii_lowercase();
    let valid_host = host_lower == "discord.com"
        || host_lower == "discordapp.com"
        || host_lower.ends_with(".discord.com")
        || host_lower.ends_with(".discordapp.com");
    if !valid_host {
        return None;
    }
    let mut parts = path.split('/');
    if parts.next()? != "channels" {
        return None;
    }
    let guild_part = parts.next()?;
    let guild_id = if guild_part == "@me" {
        None
    } else if is_snowflake(guild_part) {
        Some(guild_part.parse::<Id>().ok()?)
    } else {
        return None;
    };
    let channel_part = parts.next()?;
    let message_part = parts.next()?;
    if !is_snowflake(channel_part) || !is_snowflake(message_part) {
        return None;
    }
    Some(MessageLinkRef {
        raw_url: raw.to_owned(),
        guild_id,
        channel_id: channel_part.parse().ok()?,
        message_id: message_part.parse().ok()?,
    })
}

pub(crate) fn preview_snippet(
    content: &str,
    attachment_count: usize,
    embed_count: usize,
    sticker_count: usize,
) -> String {
    let trimmed = content.trim();
    if !trimmed.is_empty() {
        let count = trimmed.chars().count();
        if count > 220 {
            let short: String = trimmed.chars().take(217).collect();
            return format!("{short}...");
        }
        return trimmed.to_owned();
    }
    if attachment_count > 0 {
        return if attachment_count == 1 {
            "1 attachment".to_owned()
        } else {
            format!("{attachment_count} attachments")
        };
    }
    if embed_count > 0 {
        return if embed_count == 1 {
            "1 embed".to_owned()
        } else {
            format!("{embed_count} embeds")
        };
    }
    if sticker_count > 0 {
        return "Sticker".to_owned();
    }
    "Message".to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_valid_links_skipping_suppressed_and_code() {
        let txt = "Check https://discord.com/channels/123456789012345678/234567890123456789/345678901234567890 \
                   <https://discord.com/channels/123456789012345678/234567890123456789/999999999999999999> \
                   `https://ptb.discord.com/channels/@me/234567890123456789/888888888888888888` \
                   https://canary.discordapp.com/channels/@me/234567890123456789/445566778899001122";
        let found = extract_message_links(txt);
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].guild_id, Some(123456789012345678));
        assert_eq!(found[0].channel_id, 234567890123456789);
        assert_eq!(found[0].message_id, 345678901234567890);
        assert_eq!(found[1].guild_id, None);
        assert_eq!(found[1].message_id, 445566778899001122);
    }

    #[test]
    fn blacklist_and_whitelist_filter_guild_channel_author() {
        let ids = parse_id_list("11111111111111111, 22222222222222222");
        assert!(!allows_ids(
            ListMode::Blacklist,
            &ids,
            Some(11111111111111111),
            33333333333333333,
            44444444444444444
        ));
        assert!(allows_ids(
            ListMode::Blacklist,
            &ids,
            Some(99999999999999999),
            33333333333333333,
            44444444444444444
        ));
        assert!(allows_ids(
            ListMode::Whitelist,
            &ids,
            None,
            22222222222222222,
            44444444444444444
        ));
        assert!(!allows_ids(
            ListMode::Whitelist,
            &ids,
            None,
            33333333333333333,
            44444444444444444
        ));
    }
}
