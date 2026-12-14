//! Ghosted (`src/equicordplugins/ghosted/index.tsx`, GPL-3.0-or-later):
//! DM ghost detection rules (channels where your last message went unanswered past filters/timeouts).

use std::collections::HashSet;

#[derive(Clone, Debug)]
pub(crate) struct DmCandidate {
    pub channel_id: u64,
    pub is_group: bool,
    pub recipient_is_bot: bool,
    pub last_message_from_me: bool,
    pub last_message_from_other: bool,
    pub has_last_message: bool,
    pub last_message_at_ms: i64,
}

#[derive(Clone, Debug)]
pub(crate) struct Rules<'a> {
    pub ignore_group_dms: bool,
    pub ignore_bots: bool,
    pub max_inactive_ms: i64,
    pub exempted_channels: &'a HashSet<u64>,
    pub unghosted_channels: &'a HashSet<u64>,
    pub now_ms: i64,
}

/// Parses comma/whitespace-separated exempted channel IDs into a lookup set.
pub(crate) fn parse_exempted_channels(raw: &str) -> HashSet<u64> {
    raw.split([',', ' ', '\n', '\r', '\t'])
        .filter_map(|token| {
            let trimmed = token.trim();
            if trimmed.is_empty() {
                None
            } else {
                trimmed.parse::<u64>().ok()
            }
        })
        .collect()
}

/// Evaluates whether a DM channel should be marked ghosted under the configured filters.
pub(crate) fn is_dm_ghosted(dm: &DmCandidate, rules: &Rules<'_>) -> bool {
    if rules.exempted_channels.contains(&dm.channel_id)
        || rules.unghosted_channels.contains(&dm.channel_id)
    {
        return false;
    }
    if dm.is_group && rules.ignore_group_dms {
        return false;
    }
    if dm.recipient_is_bot && rules.ignore_bots {
        return false;
    }
    if !dm.has_last_message || !dm.last_message_from_me || dm.last_message_from_other {
        return false;
    }
    if rules.max_inactive_ms > 0
        && dm.last_message_at_ms > 0
        && rules.now_ms.saturating_sub(dm.last_message_at_ms) > rules.max_inactive_ms
    {
        return false;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_ghosted_dms_by_author_bot_group_exempt_and_age() {
        let exempted = parse_exempted_channels("100, 200\n300");
        assert!(exempted.contains(&200));
        let unghosted = HashSet::from([400]);

        let base = DmCandidate {
            channel_id: 1,
            is_group: false,
            recipient_is_bot: false,
            last_message_from_me: true,
            last_message_from_other: false,
            has_last_message: true,
            last_message_at_ms: 10_000,
        };
        let rules = Rules {
            ignore_group_dms: true,
            ignore_bots: true,
            max_inactive_ms: 60_000,
            exempted_channels: &exempted,
            unghosted_channels: &unghosted,
            now_ms: 30_000,
        };
        assert!(is_dm_ghosted(&base, &rules));

        assert!(!is_dm_ghosted(
            &DmCandidate {
                channel_id: 200,
                ..base.clone()
            },
            &rules
        ));
        assert!(!is_dm_ghosted(
            &DmCandidate {
                channel_id: 400,
                ..base.clone()
            },
            &rules
        ));
        assert!(!is_dm_ghosted(
            &DmCandidate {
                recipient_is_bot: true,
                ..base.clone()
            },
            &rules
        ));
        assert!(!is_dm_ghosted(
            &DmCandidate {
                is_group: true,
                ..base.clone()
            },
            &rules
        ));
        assert!(!is_dm_ghosted(
            &DmCandidate {
                last_message_from_me: false,
                ..base.clone()
            },
            &rules
        ));
        assert!(!is_dm_ghosted(
            &DmCandidate {
                last_message_at_ms: 1_000,
                ..base
            },
            &Rules {
                now_ms: 100_000,
                ..rules
            }
        ));
    }
}
