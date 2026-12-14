//! CustomStatusTimeouts (Equicord `src/equicordplugins/customStatusTimeouts`, GPL-3.0-or-later):
//! expands status clear-after duration presets with configurable seconds, minutes, hours, and days.

pub(crate) const ID: &str = "CustomStatusTimeouts";

const SECOND_MS: u64 = 1_000;
const MINUTE_MS: u64 = 60 * SECOND_MS;
const HOUR_MS: u64 = 60 * MINUTE_MS;
const DAY_MS: u64 = 24 * HOUR_MS;
const WEEK_MS: u64 = 7 * DAY_MS;
const MONTH_MS: u64 = 30 * DAY_MS;

/// Settings resolved by the UI hook for `CustomStatusTimeouts`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Options {
    pub show_forever_on_top: bool,
    pub extra_seconds: String,
    pub extra_minutes: String,
    pub extra_hours: String,
    pub extra_days: String,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            show_forever_on_top: true,
            extra_seconds: "15, 30, 45".to_owned(),
            extra_minutes: "5, 10, 30".to_owned(),
            extra_hours: "2, 4, 6, 12".to_owned(),
            extra_days: "1, 2".to_owned(),
        }
    }
}

/// One status expiration option in milliseconds (`None` = Forever / Don't clear).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TimeoutChoice {
    pub label: String,
    pub duration_ms: Option<u64>,
}

/// Parses positive integer values from a comma-separated setting string, skipping zeroes and duplicates.
pub(crate) fn parse_positive_list(raw: &str) -> Vec<u64> {
    let mut out = Vec::new();
    for part in raw.split(',') {
        let Ok(value) = part.trim().parse::<u64>() else {
            continue;
        };
        if value > 0 && !out.contains(&value) {
            out.push(value);
        }
    }
    out
}

fn unit_label(count: u64, singular: &str, plural: &str) -> String {
    let unit = if count == 1 { singular } else { plural };
    format!("For {count} {unit}")
}

/// Merges `base` duration presets with CustomStatusTimeouts extras from `options`.
pub(crate) fn duration_choices(
    base: &[(&str, Option<u64>)],
    options: &Options,
) -> Vec<TimeoutChoice> {
    let forever_on_top = options.show_forever_on_top;
    let seconds = parse_positive_list(&options.extra_seconds);
    let minutes = parse_positive_list(&options.extra_minutes);
    let hours = parse_positive_list(&options.extra_hours);
    let days = parse_positive_list(&options.extra_days);

    let mut choices: Vec<TimeoutChoice> = base
        .iter()
        .map(|(label, ms)| TimeoutChoice {
            label: (*label).to_owned(),
            duration_ms: *ms,
        })
        .collect();

    let mut push_unique = |label: String, ms: Option<u64>| {
        if !choices.iter().any(|existing| existing.duration_ms == ms) {
            choices.push(TimeoutChoice {
                label,
                duration_ms: ms,
            });
        }
    };

    for s in seconds {
        if let Some(ms) = s.checked_mul(SECOND_MS) {
            push_unique(unit_label(s, "Second", "Seconds"), Some(ms));
        }
    }
    for m in minutes {
        if let Some(ms) = m.checked_mul(MINUTE_MS) {
            push_unique(unit_label(m, "Minute", "Minutes"), Some(ms));
        }
    }
    for h in hours {
        if let Some(ms) = h.checked_mul(HOUR_MS) {
            push_unique(unit_label(h, "Hour", "Hours"), Some(ms));
        }
    }
    for d in days {
        if let Some(ms) = d.checked_mul(DAY_MS) {
            push_unique(unit_label(d, "Day", "Days"), Some(ms));
        }
    }
    for w in [1u64, 2, 3] {
        push_unique(unit_label(w, "Week", "Weeks"), Some(w * WEEK_MS));
    }
    for m in [2u64, 4] {
        push_unique(unit_label(m, "Month", "Months"), Some(m * MONTH_MS));
    }

    choices.sort_by(|a, b| match (a.duration_ms, b.duration_ms) {
        (None, None) => std::cmp::Ordering::Equal,
        (None, Some(_)) => {
            if forever_on_top {
                std::cmp::Ordering::Less
            } else {
                std::cmp::Ordering::Greater
            }
        }
        (Some(_), None) => {
            if forever_on_top {
                std::cmp::Ordering::Greater
            } else {
                std::cmp::Ordering::Less
            }
        }
        (Some(left), Some(right)) => left.cmp(&right),
    });
    choices
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn orders_forever_and_deduplicates() {
        let base = [
            ("For 15 Minutes", Some(15 * MINUTE_MS)),
            ("For 1 Hour", Some(HOUR_MS)),
            ("Forever", None),
        ];
        let mut options = Options::default();
        let choices = duration_choices(&base, &options);
        assert_eq!(choices[0].duration_ms, None);
        assert_eq!(choices[1].label, "For 15 Seconds");
        assert_eq!(choices[1].duration_ms, Some(15_000));
        assert!(
            choices
                .iter()
                .filter(|c| c.duration_ms == Some(HOUR_MS))
                .count()
                == 1
        );

        options.show_forever_on_top = false;
        let bottom = duration_choices(&base, &options);
        assert_eq!(bottom.last().and_then(|c| c.duration_ms), None);
    }

    #[test]
    fn parse_positive_list_ignores_invalid_zero_and_duplicates() {
        assert_eq!(
            parse_positive_list("15, 0, -3, 30, 15, abc, 45"),
            [15, 30, 45]
        );
    }
}
