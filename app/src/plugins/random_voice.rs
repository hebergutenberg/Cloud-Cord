//! RandomVoice (`src/equicordplugins/randomVoice/index.tsx`, GPL-3.0-or-later):
//! pure voice-channel filtering, friend priority weighting, and keybind parser.

use std::collections::HashSet;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct VoiceChannelCandidate {
    pub guild_id: u64,
    pub channel_id: u64,
    pub is_stage: bool,
    pub is_afk: bool,
    pub user_limit: Option<u32>,
    pub user_count: usize,
    pub has_friend: bool,
    pub any_muted: bool,
    pub any_deafened: bool,
    pub any_video: bool,
    pub any_stream: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct FilterCriteria {
    pub user_amount_op: String,
    pub user_amount: usize,
    pub spaces_left_op: String,
    pub spaces_left: usize,
    pub vc_limit_op: String,
    pub vc_limit: usize,
    pub servers_raw: String,
    pub avoid_stages: bool,
    pub avoid_afk: bool,
    pub prioritize_friends: bool,
    pub mute: bool,
    pub deafen: bool,
    pub video: bool,
    pub stream: bool,
    pub include_states: bool,
    pub avoid_states: bool,
    pub current_channel_id: Option<u64>,
}

pub(crate) fn compare_value(actual: usize, target: usize, op: &str) -> bool {
    // Matches Equicord's ValueOperation mapping (`<` means More than `actual > target`,
    // `>` means Less than `actual < target`, `==` means Equal).
    match op {
        "<" => actual >= target,
        ">" => actual <= target,
        "==" => actual == target,
        _ => true,
    }
}

pub(crate) fn allowed_servers(raw: &str) -> Option<HashSet<u64>> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed == "__NONE__" {
        return Some(HashSet::new());
    }
    let set = trimmed
        .split(['/', ',', ' '])
        .filter_map(|s| s.trim().parse::<u64>().ok())
        .collect();
    Some(set)
}

pub(crate) fn filter_candidates<'a>(
    candidates: &'a [VoiceChannelCandidate],
    criteria: &FilterCriteria,
) -> Vec<&'a VoiceChannelCandidate> {
    let server_filter = allowed_servers(&criteria.servers_raw);
    let mut matches: Vec<&VoiceChannelCandidate> = candidates
        .iter()
        .filter(|c| Some(c.channel_id) != criteria.current_channel_id)
        .filter(|c| {
            server_filter
                .as_ref()
                .is_none_or(|allowed| allowed.contains(&c.guild_id))
        })
        .filter(|c| !criteria.avoid_stages || !c.is_stage)
        .filter(|c| !criteria.avoid_afk || !c.is_afk)
        .filter(|c| compare_value(c.user_count, criteria.user_amount, &criteria.user_amount_op))
        .filter(|c| match c.user_limit {
            Some(limit) if limit > 0 => {
                let lim = limit as usize;
                let left = lim.saturating_sub(c.user_count);
                compare_value(lim, criteria.vc_limit, &criteria.vc_limit_op)
                    && compare_value(left, criteria.spaces_left, &criteria.spaces_left_op)
            }
            _ => true,
        })
        .filter(|c| {
            let state_checks = [
                (criteria.mute, c.any_muted),
                (criteria.deafen, c.any_deafened),
                (criteria.video, c.any_video),
                (criteria.stream, c.any_stream),
            ];
            let active: Vec<bool> = state_checks
                .into_iter()
                .filter_map(|(want, has)| want.then_some(has))
                .collect();
            if active.is_empty() {
                return true;
            }
            if criteria.avoid_states && active.iter().any(|has| *has) {
                return false;
            }
            if criteria.include_states && !active.iter().any(|has| *has) {
                return false;
            }
            true
        })
        .collect();

    if criteria.prioritize_friends {
        let friend_matches: Vec<&VoiceChannelCandidate> =
            matches.iter().copied().filter(|c| c.has_friend).collect();
        if !friend_matches.is_empty() {
            matches = friend_matches;
        }
    }
    matches
}

pub(crate) fn matches_keystroke(
    bind: &str,
    pressed_key: &str,
    ctrl: bool,
    shift: bool,
    alt: bool,
    cmd: bool,
) -> bool {
    let parts: Vec<String> = bind
        .split('+')
        .map(|p| p.trim().to_ascii_lowercase())
        .filter(|p| !p.is_empty())
        .collect();
    if parts.is_empty() {
        return false;
    }
    let want_ctrl = parts
        .iter()
        .any(|p| matches!(p.as_str(), "ctrl" | "control" | "mod"));
    let want_shift = parts.iter().any(|p| p == "shift");
    let want_alt = parts.iter().any(|p| matches!(p.as_str(), "alt" | "option"));
    let want_cmd = parts
        .iter()
        .any(|p| matches!(p.as_str(), "meta" | "cmd" | "command" | "super"));
    if want_ctrl != ctrl || want_shift != shift || want_alt != alt || want_cmd != cmd {
        return false;
    }
    let Some(main_key) = parts.iter().find(|p| {
        !matches!(
            p.as_str(),
            "ctrl"
                | "control"
                | "mod"
                | "shift"
                | "alt"
                | "option"
                | "meta"
                | "cmd"
                | "command"
                | "super"
        )
    }) else {
        return false;
    };
    pressed_key.trim().eq_ignore_ascii_case(main_key)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_stages_user_counts_and_prioritizes_friends() {
        let list = vec![
            VoiceChannelCandidate {
                guild_id: 1,
                channel_id: 10,
                is_stage: true,
                is_afk: false,
                user_limit: None,
                user_count: 4,
                has_friend: true,
                any_muted: false,
                any_deafened: false,
                any_video: false,
                any_stream: false,
            },
            VoiceChannelCandidate {
                guild_id: 1,
                channel_id: 20,
                is_stage: false,
                is_afk: false,
                user_limit: None,
                user_count: 4,
                has_friend: false,
                any_muted: false,
                any_deafened: false,
                any_video: false,
                any_stream: false,
            },
            VoiceChannelCandidate {
                guild_id: 1,
                channel_id: 30,
                is_stage: false,
                is_afk: false,
                user_limit: None,
                user_count: 5,
                has_friend: true,
                any_muted: false,
                any_deafened: false,
                any_video: false,
                any_stream: false,
            },
        ];
        let picked = filter_candidates(
            &list,
            &FilterCriteria {
                user_amount_op: "<".into(),
                user_amount: 3,
                avoid_stages: true,
                prioritize_friends: true,
                ..Default::default()
            },
        );
        assert_eq!(picked.len(), 1);
        assert_eq!(picked[0].channel_id, 30);
        assert!(matches_keystroke(
            "Ctrl+Shift+R",
            "r",
            true,
            true,
            false,
            false
        ));
        assert!(!matches_keystroke(
            "Ctrl+Shift+R",
            "r",
            true,
            false,
            false,
            false
        ));
    }
}
