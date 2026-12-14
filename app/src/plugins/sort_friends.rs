//! SortFriends (`src/plugins/sortFriendRequests`, GPL-3.0-or-later):
//! sorts pending friend requests newest-first by receipt timestamp and formats the date label.

use chrono::{DateTime, Local, NaiveDateTime};
use dc_state::User;
use std::cmp::Reverse;
use std::collections::HashMap;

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

pub(crate) fn format_request_date(raw: &str) -> Option<String> {
    let ms = parse_since_ms(raw)?;
    let dt = DateTime::from_timestamp_millis(ms)?.with_timezone(&Local);
    Some(dt.format("%b %d, %Y, %I:%M %p").to_string())
}

pub(crate) fn sort_pending(
    list: &mut [(User, u64)],
    since_by_user: &HashMap<dc_state::Id, String>,
    incoming_kind: u64,
) {
    list.sort_by_key(|(user, kind)| {
        let ts = since_by_user
            .get(&user.id)
            .and_then(|s| parse_since_ms(s))
            .unwrap_or(i64::MIN);
        (
            Reverse(ts),
            *kind != incoming_kind,
            user.display_name().to_lowercase(),
        )
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn user(id: u64, name: &str) -> User {
        User {
            id,
            username: name.to_owned(),
            ..User::default()
        }
    }

    #[test]
    fn sorts_pending_requests_by_descending_since_timestamp() {
        let mut list = vec![
            (user(1, "older"), 3),
            (user(2, "newest"), 4),
            (user(3, "middle"), 3),
        ];
        let mut since = HashMap::new();
        since.insert(1, "2026-01-01T10:00:00Z".to_owned());
        since.insert(2, "2026-03-10T15:30:00Z".to_owned());
        since.insert(3, "2026-02-05T12:00:00Z".to_owned());
        sort_pending(&mut list, &since, 3);
        let ids: Vec<u64> = list.iter().map(|(u, _)| u.id).collect();
        assert_eq!(ids, vec![2, 3, 1]);
        assert!(format_request_date("2026-03-10T15:30:00Z").is_some());
    }
}
