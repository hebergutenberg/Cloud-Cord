//! VoiceJoinMessages (`src/equicordplugins/voiceJoinMessages`, GPL-3.0-or-later):
//! decides which friend voice joins trigger local DM notices and formats the notice text.

use dc_state::Id;

pub(crate) fn parse_id_list(raw: &str) -> Vec<Id> {
    raw.split(|c: char| c == ',' || c.is_whitespace())
        .filter_map(|part| {
            let trimmed = part.trim();
            trimmed.parse::<Id>().ok().filter(|&id| id != 0)
        })
        .collect()
}

pub(crate) fn friend_allowed(
    user_id: Id,
    is_friend: bool,
    is_blocked: bool,
    ignore_blocked: bool,
    allowed_raw: &str,
    ignored_raw: &str,
) -> bool {
    if ignore_blocked && is_blocked {
        return false;
    }
    if !is_friend {
        return false;
    }
    if parse_id_list(ignored_raw).contains(&user_id) {
        return false;
    }
    let allow = parse_id_list(allowed_raw);
    allow.is_empty() || allow.contains(&user_id)
}

pub(crate) fn human_friendly_join(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [a] => a.clone(),
        [a, b] => format!("{a} and {b}"),
        [rest @ .., last] => format!("{}, and {last}", rest.join(", ")),
    }
}

pub(crate) fn build_join_message(
    channel_id: Id,
    other_members: &[Id],
    show_members: bool,
    show_count: bool,
) -> String {
    let mut suffix = String::new();
    if show_members || show_count {
        let count = other_members.len();
        if count == 0 {
            suffix.push_str(", nobody else is in the voice channel");
        } else {
            if show_count {
                let plural = if count == 1 { "member" } else { "members" };
                suffix.push_str(&format!(" with {count} other {plural}"));
            }
            if show_members {
                let sep = if show_count { ", " } else { " with " };
                let mentions: Vec<String> =
                    other_members.iter().map(|id| format!("<@{id}>")).collect();
                suffix.push_str(sep);
                suffix.push_str(&human_friendly_join(&mentions));
            }
        }
    }
    format!("Joined voice channel <#{channel_id}>{suffix}")
}

pub(crate) fn message_flags(silent: bool) -> u64 {
    let base = 1 << 6;
    if silent { base | (1 << 12) } else { base }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_friend_lists_and_formats_join_text() {
        assert!(!friend_allowed(10, false, false, true, "", ""));
        assert!(!friend_allowed(10, true, true, true, "", ""));
        assert!(!friend_allowed(10, true, false, true, "11", ""));
        assert!(friend_allowed(11, true, false, true, "11", ""));
        assert!(!friend_allowed(11, true, false, true, "11", "11"));

        assert_eq!(
            build_join_message(50, &[], true, false),
            "Joined voice channel <#50>, nobody else is in the voice channel"
        );
        assert_eq!(
            build_join_message(50, &[2, 3, 4], true, true),
            "Joined voice channel <#50> with 3 other members, <@2>, <@3>, and <@4>"
        );
        assert_eq!(message_flags(false), 64);
        assert_eq!(message_flags(true), 64 + 4096);
    }
}
