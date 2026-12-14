//! CustomTimestamps (Equicord `src/equicordplugins/customTimestamps`, GPL-3.0-or-later):
//! persistent custom Moment.js timestamp templates (`plugin-custom-timestamps`) and formatter.

use chrono::{DateTime, Datelike, Local, Timelike};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::cell::RefCell;

const STORE_KEY: &str = "plugin-custom-timestamps";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Formats {
    #[serde(rename = "cozyFormat")]
    pub cozy_format: String,
    #[serde(rename = "compactFormat")]
    pub compact_format: String,
    #[serde(rename = "tooltipFormat")]
    pub tooltip_format: String,
    #[serde(rename = "ariaLabelFormat")]
    pub aria_label_format: String,
    #[serde(rename = "sameDayFormat")]
    pub same_day_format: String,
    #[serde(rename = "lastDayFormat")]
    pub last_day_format: String,
    #[serde(rename = "lastWeekFormat")]
    pub last_week_format: String,
    #[serde(rename = "sameElseFormat")]
    pub same_else_format: String,
}

impl Default for Formats {
    fn default() -> Self {
        Self {
            cozy_format: "[calendar]".to_owned(),
            compact_format: "LT".to_owned(),
            tooltip_format: "LLLL • [relative]".to_owned(),
            aria_label_format: "[calendar]".to_owned(),
            same_day_format: "[Today at] HH:mm:ss".to_owned(),
            last_day_format: "[Yesterday at] HH:mm:ss".to_owned(),
            last_week_format: "ddd DD.MM.YYYY HH:mm:ss".to_owned(),
            same_else_format: "ddd DD.MM.YYYY HH:mm:ss".to_owned(),
        }
    }
}

thread_local! {
    static CACHE: RefCell<Option<Formats>> = const { RefCell::new(None) };
}

fn load() -> Formats {
    crate::storage::get(STORE_KEY)
        .as_ref()
        .and_then(|v| serde_json::from_value::<Formats>(v.clone()).ok())
        .unwrap_or_default()
}

fn save(formats: &Formats) {
    let val = serde_json::to_value(formats).unwrap_or(Value::Null);
    crate::storage::set(STORE_KEY, val);
}

/// Returns the active CustomTimestamps format settings.
pub(crate) fn formats() -> Formats {
    CACHE.with(|cell| cell.borrow_mut().get_or_insert_with(load).clone())
}

/// Updates the stored CustomTimestamps format settings.
pub(crate) fn set_formats(next: Formats) {
    CACHE.with(|cell| *cell.borrow_mut() = Some(next.clone()));
    save(&next);
}

/// Resets CustomTimestamps format templates to upstream defaults.
pub(crate) fn reset_formats() -> Formats {
    let next = Formats::default();
    set_formats(next.clone());
    next
}

/// Returns a relative description matching Moment's `fromNow` style.
pub(crate) fn relative_phrase(local: DateTime<Local>, now: DateTime<Local>) -> String {
    let diff = now.timestamp() - local.timestamp();
    let future = diff < 0;
    let abs = diff.unsigned_abs();
    let unit = if abs < 45 {
        "a few seconds".to_owned()
    } else if abs < 90 {
        "a minute".to_owned()
    } else if abs < 45 * 60 {
        format!("{} minutes", (abs + 30) / 60)
    } else if abs < 90 * 60 {
        "an hour".to_owned()
    } else if abs < 22 * 3600 {
        format!("{} hours", (abs + 1800) / 3600)
    } else if abs < 36 * 3600 {
        "a day".to_owned()
    } else if abs < 26 * 86400 {
        format!("{} days", (abs + 43200) / 86400)
    } else if abs < 45 * 86400 {
        "a month".to_owned()
    } else if abs < 320 * 86400 {
        format!("{} months", ((abs / 86400) + 15) / 30)
    } else if abs < 548 * 86400 {
        "a year".to_owned()
    } else {
        format!("{} years", ((abs / 86400) + 182) / 365)
    };
    if future {
        format!("in {unit}")
    } else {
        format!("{unit} ago")
    }
}

fn calendar_template(local: DateTime<Local>, now: DateTime<Local>, formats: &Formats) -> &str {
    let days = (local.date_naive() - now.date_naive()).num_days();
    if days == 0 {
        &formats.same_day_format
    } else if days == -1 {
        &formats.last_day_format
    } else if (-6..=-2).contains(&days) {
        &formats.last_week_format
    } else {
        &formats.same_else_format
    }
}

fn ordinal(n: u32) -> String {
    let suffix = match (n % 10, n % 100) {
        (_, 11..=13) => "th",
        (1, _) => "st",
        (2, _) => "nd",
        (3, _) => "rd",
        _ => "th",
    };
    format!("{n}{suffix}")
}

/// Formats `local` with Moment.js tokens, `[calendar]`, `[relative]`, and `[escaped]` literals.
pub(crate) fn format_moment(
    template: &str,
    local: DateTime<Local>,
    now: DateTime<Local>,
    formats: &Formats,
) -> String {
    format_moment_inner(template, local, now, formats, 0)
}

fn format_moment_inner(
    template: &str,
    local: DateTime<Local>,
    now: DateTime<Local>,
    formats: &Formats,
    depth: u8,
) -> String {
    let hour24 = local.hour();
    let hour12 = match hour24 % 12 {
        0 => 12,
        h => h,
    };
    let am_upper = if hour24 < 12 { "AM" } else { "PM" };
    let am_lower = if hour24 < 12 { "am" } else { "pm" };
    let month_full = local.format("%B").to_string();
    let month_short = local.format("%b").to_string();
    let weekday_full = local.format("%A").to_string();
    let weekday_short = local.format("%a").to_string();
    let weekday_min: String = weekday_short.chars().take(2).collect();

    let mut out = String::with_capacity(template.len() * 2);
    let mut rest = template;
    while !rest.is_empty() {
        if rest.starts_with("[calendar]") {
            if depth < 2 {
                let cal = calendar_template(local, now, formats);
                out.push_str(&format_moment_inner(cal, local, now, formats, depth + 1));
            }
            rest = &rest["[calendar]".len()..];
            continue;
        }
        if rest.starts_with("[relative]") {
            out.push_str(&relative_phrase(local, now));
            rest = &rest["[relative]".len()..];
            continue;
        }
        if rest.starts_with('[')
            && let Some(end) = rest.find(']')
        {
            out.push_str(&rest[1..end]);
            rest = &rest[end + 1..];
            continue;
        }

        let tokens: &[(&str, &str)] = &[
            ("LLLL", "dddd, MMMM D, YYYY h:mm A"),
            ("llll", "ddd, MMM D, YYYY h:mm A"),
            ("LLL", "MMMM D, YYYY h:mm A"),
            ("lll", "MMM D, YYYY h:mm A"),
            ("LL", "MMMM D, YYYY"),
            ("ll", "MMM D, YYYY"),
            ("LTS", "h:mm:ss A"),
            ("LT", "h:mm A"),
        ];
        if let Some((tok, expanded)) = tokens.iter().find(|(t, _)| rest.starts_with(t)) {
            out.push_str(&format_moment_inner(
                expanded,
                local,
                now,
                formats,
                depth + 1,
            ));
            rest = &rest[tok.len()..];
            continue;
        }

        let matched = if rest.starts_with("YYYY") {
            Some(("YYYY", format!("{:04}", local.year())))
        } else if rest.starts_with("YY") {
            Some(("YY", format!("{:02}", local.year().rem_euclid(100))))
        } else if rest.starts_with("MMMM") {
            Some(("MMMM", month_full.clone()))
        } else if rest.starts_with("MMM") {
            Some(("MMM", month_short.clone()))
        } else if rest.starts_with("MM") {
            Some(("MM", format!("{:02}", local.month())))
        } else if rest.starts_with('M') {
            Some(("M", local.month().to_string()))
        } else if rest.starts_with("DDDD") {
            Some(("DDDD", format!("{:03}", local.ordinal())))
        } else if rest.starts_with("DDD") {
            Some(("DDD", local.ordinal().to_string()))
        } else if rest.starts_with("DD") {
            Some(("DD", format!("{:02}", local.day())))
        } else if rest.starts_with("Do") {
            Some(("Do", ordinal(local.day())))
        } else if rest.starts_with('D') {
            Some(("D", local.day().to_string()))
        } else if rest.starts_with("dddd") {
            Some(("dddd", weekday_full.clone()))
        } else if rest.starts_with("ddd") {
            Some(("ddd", weekday_short.clone()))
        } else if rest.starts_with("dd") {
            Some(("dd", weekday_min.clone()))
        } else if rest.starts_with('d') {
            Some(("d", local.weekday().num_days_from_sunday().to_string()))
        } else if rest.starts_with("HH") {
            Some(("HH", format!("{hour24:02}")))
        } else if rest.starts_with('H') {
            Some(("H", hour24.to_string()))
        } else if rest.starts_with("hh") {
            Some(("hh", format!("{hour12:02}")))
        } else if rest.starts_with('h') {
            Some(("h", hour12.to_string()))
        } else if rest.starts_with("mm") {
            Some(("mm", format!("{:02}", local.minute())))
        } else if rest.starts_with('m') {
            Some(("m", local.minute().to_string()))
        } else if rest.starts_with("ss") {
            Some(("ss", format!("{:02}", local.second())))
        } else if rest.starts_with('s') {
            Some(("s", local.second().to_string()))
        } else if rest.starts_with('A') {
            Some(("A", am_upper.to_owned()))
        } else if rest.starts_with('a') {
            Some(("a", am_lower.to_owned()))
        } else if rest.starts_with('L') {
            Some((
                "L",
                format!(
                    "{:02}/{:02}/{:04}",
                    local.month(),
                    local.day(),
                    local.year()
                ),
            ))
        } else if rest.starts_with('l') {
            Some((
                "l",
                format!("{}/{}/{}", local.month(), local.day(), local.year()),
            ))
        } else if rest.starts_with('X') {
            Some(("X", local.timestamp().to_string()))
        } else if rest.starts_with('x') {
            Some(("x", local.timestamp_millis().to_string()))
        } else {
            None
        };

        if let Some((tok, rendered)) = matched {
            out.push_str(&rendered);
            rest = &rest[tok.len()..];
        } else if let Some(ch) = rest.chars().next() {
            out.push(ch);
            rest = &rest[ch.len_utf8()..];
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn formats_calendar_relative_and_moment_tokens() {
        let now = Local.with_ymd_and_hms(2026, 11, 28, 15, 30, 0).unwrap();
        let same_day = Local.with_ymd_and_hms(2026, 11, 28, 15, 25, 0).unwrap();
        let yesterday = Local.with_ymd_and_hms(2026, 11, 27, 9, 5, 3).unwrap();
        let older = Local.with_ymd_and_hms(2026, 10, 1, 8, 4, 2).unwrap();
        let fmts = Formats::default();

        assert_eq!(
            format_moment(&fmts.cozy_format, same_day, now, &fmts),
            "Today at 15:25:00"
        );
        assert_eq!(
            format_moment(&fmts.cozy_format, yesterday, now, &fmts),
            "Yesterday at 09:05:03"
        );
        assert_eq!(
            format_moment(&fmts.compact_format, same_day, now, &fmts),
            "3:25 PM"
        );
        assert_eq!(
            format_moment(&fmts.tooltip_format, same_day, now, &fmts),
            "Saturday, November 28, 2026 3:25 PM • 5 minutes ago"
        );
        assert_eq!(
            format_moment("MMM Do YYYY HH:mm", older, now, &fmts),
            "Oct 1st 2026 08:04"
        );
    }
}
