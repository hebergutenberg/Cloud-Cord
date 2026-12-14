//! Pure logic for Timezones (`src/equicordplugins/timezones`, GPL-3.0-or-later):
//! resolves IANA / UTC offset timezones, formats local message/profile timestamps with optional 24h
//! display and zone abbreviations, and parses `timezone.creations.works/list` payloads.

use chrono::{DateTime, FixedOffset, Local, Timelike, Utc};
use serde_json::Value;
use std::collections::HashMap;

#[derive(Clone, Copy, Debug)]
pub(crate) struct KnownZone {
    pub id: &'static str,
    pub abbr: &'static str,
    pub offset_minutes: i32,
}

/// Curated set of common IANA timezones and UTC offsets for offline formatting & selection.
pub(crate) const KNOWN_ZONES: &[KnownZone] = &[
    KnownZone {
        id: "UTC",
        abbr: "UTC",
        offset_minutes: 0,
    },
    KnownZone {
        id: "Europe/London",
        abbr: "GMT",
        offset_minutes: 0,
    },
    KnownZone {
        id: "Europe/Dublin",
        abbr: "GMT",
        offset_minutes: 0,
    },
    KnownZone {
        id: "Europe/Lisbon",
        abbr: "WET",
        offset_minutes: 0,
    },
    KnownZone {
        id: "Europe/Paris",
        abbr: "CET",
        offset_minutes: 60,
    },
    KnownZone {
        id: "Europe/Berlin",
        abbr: "CET",
        offset_minutes: 60,
    },
    KnownZone {
        id: "Europe/Amsterdam",
        abbr: "CET",
        offset_minutes: 60,
    },
    KnownZone {
        id: "Europe/Madrid",
        abbr: "CET",
        offset_minutes: 60,
    },
    KnownZone {
        id: "Europe/Rome",
        abbr: "CET",
        offset_minutes: 60,
    },
    KnownZone {
        id: "Europe/Warsaw",
        abbr: "CET",
        offset_minutes: 60,
    },
    KnownZone {
        id: "Europe/Stockholm",
        abbr: "CET",
        offset_minutes: 60,
    },
    KnownZone {
        id: "Europe/Athens",
        abbr: "EET",
        offset_minutes: 120,
    },
    KnownZone {
        id: "Europe/Helsinki",
        abbr: "EET",
        offset_minutes: 120,
    },
    KnownZone {
        id: "Europe/Bucharest",
        abbr: "EET",
        offset_minutes: 120,
    },
    KnownZone {
        id: "Europe/Kyiv",
        abbr: "EET",
        offset_minutes: 120,
    },
    KnownZone {
        id: "Europe/Istanbul",
        abbr: "TRT",
        offset_minutes: 180,
    },
    KnownZone {
        id: "Europe/Moscow",
        abbr: "MSK",
        offset_minutes: 180,
    },
    KnownZone {
        id: "America/New_York",
        abbr: "EST",
        offset_minutes: -300,
    },
    KnownZone {
        id: "America/Toronto",
        abbr: "EST",
        offset_minutes: -300,
    },
    KnownZone {
        id: "America/Detroit",
        abbr: "EST",
        offset_minutes: -300,
    },
    KnownZone {
        id: "America/Chicago",
        abbr: "CST",
        offset_minutes: -360,
    },
    KnownZone {
        id: "America/Mexico_City",
        abbr: "CST",
        offset_minutes: -360,
    },
    KnownZone {
        id: "America/Denver",
        abbr: "MST",
        offset_minutes: -420,
    },
    KnownZone {
        id: "America/Phoenix",
        abbr: "MST",
        offset_minutes: -420,
    },
    KnownZone {
        id: "America/Los_Angeles",
        abbr: "PST",
        offset_minutes: -480,
    },
    KnownZone {
        id: "America/Vancouver",
        abbr: "PST",
        offset_minutes: -480,
    },
    KnownZone {
        id: "America/Anchorage",
        abbr: "AKST",
        offset_minutes: -540,
    },
    KnownZone {
        id: "Pacific/Honolulu",
        abbr: "HST",
        offset_minutes: -600,
    },
    KnownZone {
        id: "America/Halifax",
        abbr: "AST",
        offset_minutes: -240,
    },
    KnownZone {
        id: "America/St_Johns",
        abbr: "NST",
        offset_minutes: -210,
    },
    KnownZone {
        id: "America/Sao_Paulo",
        abbr: "BRT",
        offset_minutes: -180,
    },
    KnownZone {
        id: "America/Argentina/Buenos_Aires",
        abbr: "ART",
        offset_minutes: -180,
    },
    KnownZone {
        id: "America/Santiago",
        abbr: "CLT",
        offset_minutes: -240,
    },
    KnownZone {
        id: "America/Bogota",
        abbr: "COT",
        offset_minutes: -300,
    },
    KnownZone {
        id: "Asia/Dubai",
        abbr: "GST",
        offset_minutes: 240,
    },
    KnownZone {
        id: "Asia/Karachi",
        abbr: "PKT",
        offset_minutes: 300,
    },
    KnownZone {
        id: "Asia/Kolkata",
        abbr: "IST",
        offset_minutes: 330,
    },
    KnownZone {
        id: "Asia/Dhaka",
        abbr: "BST",
        offset_minutes: 360,
    },
    KnownZone {
        id: "Asia/Bangkok",
        abbr: "ICT",
        offset_minutes: 420,
    },
    KnownZone {
        id: "Asia/Jakarta",
        abbr: "WIB",
        offset_minutes: 420,
    },
    KnownZone {
        id: "Asia/Singapore",
        abbr: "SGT",
        offset_minutes: 480,
    },
    KnownZone {
        id: "Asia/Shanghai",
        abbr: "CST",
        offset_minutes: 480,
    },
    KnownZone {
        id: "Asia/Hong_Kong",
        abbr: "HKT",
        offset_minutes: 480,
    },
    KnownZone {
        id: "Asia/Taipei",
        abbr: "CST",
        offset_minutes: 480,
    },
    KnownZone {
        id: "Asia/Manila",
        abbr: "PHT",
        offset_minutes: 480,
    },
    KnownZone {
        id: "Asia/Seoul",
        abbr: "KST",
        offset_minutes: 540,
    },
    KnownZone {
        id: "Asia/Tokyo",
        abbr: "JST",
        offset_minutes: 540,
    },
    KnownZone {
        id: "Australia/Perth",
        abbr: "AWST",
        offset_minutes: 480,
    },
    KnownZone {
        id: "Australia/Adelaide",
        abbr: "ACST",
        offset_minutes: 570,
    },
    KnownZone {
        id: "Australia/Sydney",
        abbr: "AEST",
        offset_minutes: 600,
    },
    KnownZone {
        id: "Australia/Melbourne",
        abbr: "AEST",
        offset_minutes: 600,
    },
    KnownZone {
        id: "Australia/Brisbane",
        abbr: "AEST",
        offset_minutes: 600,
    },
    KnownZone {
        id: "Pacific/Auckland",
        abbr: "NZST",
        offset_minutes: 720,
    },
    KnownZone {
        id: "Africa/Cairo",
        abbr: "EET",
        offset_minutes: 120,
    },
    KnownZone {
        id: "Africa/Johannesburg",
        abbr: "SAST",
        offset_minutes: 120,
    },
    KnownZone {
        id: "Africa/Lagos",
        abbr: "WAT",
        offset_minutes: 60,
    },
];

/// Parse an IANA name or `UTC+H[:MM]` / `GMT-H` string into `(FixedOffset, abbr)`.
pub(crate) fn resolve_zone(zone: &str) -> Option<(FixedOffset, String)> {
    let trimmed = zone.trim();
    if let Some(known) = KNOWN_ZONES
        .iter()
        .find(|z| z.id.eq_ignore_ascii_case(trimmed))
    {
        return FixedOffset::east_opt(known.offset_minutes * 60)
            .map(|off| (off, known.abbr.to_owned()));
    }
    let upper = trimmed.to_ascii_uppercase();
    if let Some(rest) = upper
        .strip_prefix("UTC")
        .or_else(|| upper.strip_prefix("GMT"))
    {
        if rest.is_empty() {
            return FixedOffset::east_opt(0).map(|off| (off, "UTC".to_owned()));
        }
        let sign = match rest.as_bytes().first().copied() {
            Some(b'+') => 1,
            Some(b'-') => -1,
            _ => return None,
        };
        let digits = &rest[1..];
        let (h_str, m_str) = digits.split_once(':').unwrap_or((digits, "0"));
        let hours: i32 = h_str.parse().ok()?;
        let mins: i32 = m_str.parse().ok()?;
        if hours > 14 || mins >= 60 {
            return None;
        }
        let secs = sign * (hours * 3600 + mins * 60);
        return FixedOffset::east_opt(secs).map(|off| (off, trimmed.to_owned()));
    }
    None
}

pub(crate) fn is_local_offset(offset: FixedOffset) -> bool {
    Local::now().offset().local_minus_utc() == offset.local_minus_utc()
}

pub(crate) fn format_display(
    zone: &str,
    at_utc: DateTime<Utc>,
    twenty_four: bool,
    show_info: bool,
    show_local_tz: bool,
    in_message: bool,
) -> Option<(String, String)> {
    let (offset, abbr) = resolve_zone(zone)?;
    let dt = at_utc.with_timezone(&offset);
    let short = if twenty_four {
        format!("{:02}:{:02}", dt.hour(), dt.minute())
    } else {
        let hour12 = match dt.hour() % 12 {
            0 => 12,
            h => h,
        };
        let suffix = if dt.hour() < 12 { "AM" } else { "PM" };
        format!("{hour12}:{:02} {suffix}", dt.minute())
    };
    let local = is_local_offset(offset);
    let is_hidden_local = local && !show_local_tz;
    let display = if show_info {
        if is_hidden_local {
            if in_message {
                abbr.clone()
            } else {
                "local".to_owned()
            }
        } else {
            format!("{short} {abbr}")
        }
    } else {
        short
    };
    let long = if is_hidden_local {
        format!(
            "{} (Your local timezone)",
            dt.format("%A, %B %-d, %Y at %H:%M")
        )
    } else {
        format!("{} ({zone})", dt.format("%A, %B %-d, %Y at %H:%M"))
    };
    Some((display, long))
}

pub(crate) fn parse_database_list(body: &Value) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let Some(obj) = body.as_object() else {
        return map;
    };
    for (uid, entry) in obj {
        if let Some(tz) = entry["timezone"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            map.insert(uid.clone(), tz.to_owned());
        }
    }
    map
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    use serde_json::json;

    #[test]
    fn formats_known_and_custom_utc_timezones() {
        let ts = Utc.with_ymd_and_hms(2026, 6, 15, 15, 30, 0).unwrap();
        let (shown, long) = format_display("Asia/Tokyo", ts, true, true, true, true).unwrap();
        assert_eq!(shown, "00:30 JST");
        assert!(long.contains("Asia/Tokyo"));
        assert!(resolve_zone("UTC+2:30").is_some());
    }

    #[test]
    fn parses_database_timezone_list() {
        let body = json!({
            "123": {"timezone": "America/New_York"},
            "456": {"timezone": null}
        });
        let parsed = parse_database_list(&body);
        assert_eq!(
            parsed.get("123").map(String::as_str),
            Some("America/New_York")
        );
        assert!(!parsed.contains_key("456"));
    }
}
