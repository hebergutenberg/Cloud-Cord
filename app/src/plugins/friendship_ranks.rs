//! FriendshipRanks (`src/equicordplugins/friendshipRanks`, GPL-3.0-or-later):
//! pure milestone tier calculation for friend duration badges.

use chrono::{DateTime, NaiveDateTime};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct RankTier {
    pub title: &'static str,
    pub description: &'static str,
    pub min_days: u64,
    pub rgb: [u8; 3],
    pub badge_text: &'static str,
}

pub(crate) const RANKS: &[RankTier] = &[
    RankTier {
        title: "Besties",
        description: "You have been friends for five years or more.",
        min_days: 1826,
        rgb: [0x55, 0xac, 0xee],
        badge_text: "5Y+",
    },
    RankTier {
        title: "Royal",
        description: "You have been friends for two years.",
        min_days: 730,
        rgb: [0xaa, 0x8e, 0xd6],
        badge_text: "2Y",
    },
    RankTier {
        title: "Star",
        description: "You have been friends for one year.",
        min_days: 365,
        rgb: [0xff, 0xac, 0x33],
        badge_text: "1Y",
    },
    RankTier {
        title: "Fighter",
        description: "You have been friends for six months.",
        min_days: 182,
        rgb: [0xe8, 0x5d, 0x75],
        badge_text: "6M",
    },
    RankTier {
        title: "Burning",
        description: "You have been friends for three months.",
        min_days: 90,
        rgb: [0xdd, 0x2e, 0x44],
        badge_text: "3M",
    },
    RankTier {
        title: "Blooming",
        description: "You have been friends for one month.",
        min_days: 30,
        rgb: [0xf4, 0x90, 0x0c],
        badge_text: "1M",
    },
    RankTier {
        title: "Sprout",
        description: "Your friendship has just started.",
        min_days: 0,
        rgb: [0x77, 0xb2, 0x55],
        badge_text: "S",
    },
];

pub(crate) fn parse_since_ms(raw: &str) -> Option<i64> {
    let trimmed = raw.trim();
    if let Ok(dt) = DateTime::parse_from_rfc3339(trimmed) {
        return Some(dt.timestamp_millis());
    }
    NaiveDateTime::parse_from_str(trimmed, "%Y-%m-%dT%H:%M:%S")
        .or_else(|_| NaiveDateTime::parse_from_str(trimmed, "%Y-%m-%d %H:%M:%S"))
        .ok()
        .map(|ndt| ndt.and_utc().timestamp_millis())
}

/// Whole elapsed days between `since` and `now_ms`, clamped to at least 0.
pub(crate) fn days_friends(since: &str, now_ms: i64) -> Option<u64> {
    let since_ms = parse_since_ms(since)?;
    let diff = (now_ms - since_ms).max(0);
    Some((diff / 86_400_000) as u64)
}

/// Returns the matching friendship tier for a given elapsed day count.
pub(crate) fn rank_for_days(days: u64) -> &'static RankTier {
    RANKS
        .iter()
        .find(|rank| days >= rank.min_days)
        .unwrap_or(&RANKS[RANKS.len() - 1])
}

/// Formats `since` into a readable short date (for example `"Nov 15, 2024"`).
pub(crate) fn format_since_date(since: &str) -> Option<String> {
    let ms = parse_since_ms(since)?;
    let dt = DateTime::from_timestamp_millis(ms)?;
    Some(dt.format("%b %d, %Y").to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn milestone_thresholds_resolve_expected_ranks() {
        assert_eq!(rank_for_days(0).title, "Sprout");
        assert_eq!(rank_for_days(29).title, "Sprout");
        assert_eq!(rank_for_days(30).title, "Blooming");
        assert_eq!(rank_for_days(90).title, "Burning");
        assert_eq!(rank_for_days(182).title, "Fighter");
        assert_eq!(rank_for_days(365).title, "Star");
        assert_eq!(rank_for_days(730).title, "Royal");
        assert_eq!(rank_for_days(1826).title, "Besties");
    }

    #[test]
    fn elapsed_days_and_date_parse_rfc3339() {
        let start = "2024-01-01T00:00:00+00:00";
        let start_ms = parse_since_ms(start).unwrap();
        let now_ms = start_ms + 366 * 86_400_000;
        assert_eq!(days_friends(start, now_ms), Some(366));
        assert_eq!(format_since_date(start).as_deref(), Some("Jan 01, 2024"));
    }
}
