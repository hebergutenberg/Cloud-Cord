//! ReplyTimestamp (Vencord `src/plugins/replyTimestamp`, GPL-3.0-or-later): a loaded reply preview starts with the
//! time of the message it answers. Not part of the pinned client.
//!
//! The original puts its `Timestamp` first among the preview's children (after the clickable spine, before the
//! avatar), with `margin-inline-end: .5rem`: on the same day as the reply the time alone (`dateFormat(ts, "LT")`),
//! otherwise `calendarFormat(ts)` ("Yesterday at 2:07 AM", "11/27/2026 2:07 AM"). Its `[` and `]` are the message
//! timestamp's `separator`, which is hidden on screen.

use chrono::{DateTime, Local};

/// What the preview shows for a replied message written at `replied`, for a reply written at `reply`.
pub(super) fn stamp(
    replied: DateTime<Local>,
    reply: DateTime<Local>,
    now: DateTime<Local>,
) -> String {
    if replied.date_naive() == reply.date_naive() {
        super::super::timestamps::long("LT", &replied)
    } else {
        super::super::timestamps::calendar_time(replied, now, false)
    }
}

/// The preview's time, or `None` with the plugin off.
pub(in crate::ui) fn reply_timestamp(
    replied: DateTime<Local>,
    reply: DateTime<Local>,
) -> Option<String> {
    crate::plugin_on!("ReplyTimestamp").then(|| stamp(replied, reply, Local::now()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn the_same_day_shows_the_time_and_others_the_calendar() {
        let at = |day, hour| Local.with_ymd_and_hms(2026, 11, day, hour, 7, 0).unwrap();
        let now = at(28, 12);
        let today = stamp(at(28, 2), at(28, 9), now);
        assert_eq!(
            today,
            super::super::super::timestamps::long("LT", &at(28, 2))
        );
        let yesterday = stamp(at(27, 2), at(28, 9), now);
        assert_ne!(yesterday, today);
        assert!(yesterday.contains(&today), "{yesterday} holds {today}");
        assert_eq!(
            stamp(at(20, 2), at(28, 9), now),
            super::super::super::timestamps::calendar_time(at(20, 2), now, false)
        );
        assert!(reply_timestamp(at(28, 2), at(28, 9)).is_none());
    }
}
