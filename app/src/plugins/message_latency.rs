//! MessageLatency (Vencord `src/plugins/messageLatency`, GPL-3.0-or-later):
//! computes send-to-receive delta between a message's snowflake ID and its client nonce snowflake.

use dc_state::Id;

/// Discord epoch (2015-01-01T00:00:00.000Z) in Unix milliseconds.
const DISCORD_EPOCH: i64 = 1_420_070_400_000;
/// Upstream workaround offset for old Discord Android Kotlin client nonces (~17 days in ms).
const DISCORD_KT_DELAY_MS: i64 = 1_471_228_928;
const ONE_DAY_MS: i64 = 86_400_000;
const TROLL_LIMIT_MS: i64 = 120_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FillTone {
    Positive,
    Warning,
    Danger,
    Muted,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LatencyInfo {
    pub delta_text: Option<String>,
    pub ahead: bool,
    pub fill: [FillTone; 3],
    pub discord_kotlin: bool,
    pub tooltip: String,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Options {
    pub latency_secs: f64,
    pub detect_discord_kotlin: bool,
    pub show_millis: bool,
    pub ignore_self: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            latency_secs: 2.0,
            detect_discord_kotlin: true,
            show_millis: false,
            ignore_self: false,
        }
    }
}

pub(crate) fn extract_timestamp_ms(snowflake: u64) -> i64 {
    ((snowflake >> 22) as i64) + DISCORD_EPOCH
}

/// Formats `delta_ms` using the upstream unit order (`days`, `hours`, `minutes`, `seconds`, optional `milliseconds`).
pub(crate) fn format_delta(delta_ms: i64, show_millis: bool) -> String {
    let delta = delta_ms.unsigned_abs();
    let days = delta / (60 * 60 * 24 * 1000);
    let hours = (delta / (60 * 60 * 1000)) % 24;
    let minutes = (delta / (60 * 1000)) % 60;
    let seconds = (delta / 1000) % 60;
    let millis = delta % 1000;

    let parts: [(&str, u64, bool); 5] = [
        ("days", days, false),
        ("hours", hours, false),
        ("minutes", minutes, false),
        ("seconds", seconds, !show_millis),
        (
            "milliseconds",
            if show_millis { millis } else { 0 },
            show_millis,
        ),
    ];

    let mut out = String::new();
    for (unit, value, join_and) in parts {
        if value == 0 {
            continue;
        }
        let label = if value == 1 {
            &unit[..unit.len() - 1]
        } else {
            unit
        };
        if !out.is_empty() {
            out.push_str(if join_and { " and " } else { " " });
        }
        out.push_str(&format!("{value} {label}"));
    }

    if out.is_empty() {
        "0 seconds".to_owned()
    } else {
        out
    }
}

/// Computes message send latency for `(message_id, nonce, author_id, me_id, is_bot)`.
pub(crate) fn compute(
    message_id: Id,
    nonce: Option<&str>,
    author_id: Id,
    me_id: Option<Id>,
    is_bot: bool,
    options: &Options,
) -> Option<LatencyInfo> {
    if is_bot {
        return None;
    }
    if options.ignore_self && me_id == Some(author_id) {
        return None;
    }
    let nonce_id = nonce?.trim().parse::<u64>().ok()?;
    if nonce_id == 0 {
        return None;
    }

    let mut is_discord_kotlin = false;
    let mut delta = extract_timestamp_ms(message_id) - extract_timestamp_ms(nonce_id);
    if !options.show_millis {
        delta = ((delta as f64 / 1000.0).round() as i64) * 1000;
    }
    if -delta >= DISCORD_KT_DELAY_MS - ONE_DAY_MS {
        is_discord_kotlin = options.detect_discord_kotlin;
        delta += DISCORD_KT_DELAY_MS;
    }

    let abs = delta.abs();
    let ahead = abs != delta;
    let latency_ms = (options.latency_secs.max(0.0) * 1000.0).round() as i64;
    let meets_threshold = abs >= latency_ms;
    if !meets_threshold && !is_discord_kotlin {
        return None;
    }

    let delta_text = meets_threshold.then(|| format_delta(abs, options.show_millis));
    let fill = if is_discord_kotlin {
        [FillTone::Positive, FillTone::Positive, FillTone::Muted]
    } else if delta >= TROLL_LIMIT_MS || ahead {
        [FillTone::Muted, FillTone::Muted, FillTone::Muted]
    } else if delta >= latency_ms.saturating_mul(2) {
        [FillTone::Danger, FillTone::Muted, FillTone::Muted]
    } else {
        [FillTone::Warning, FillTone::Warning, FillTone::Muted]
    };

    let mut tooltip = match &delta_text {
        None => "User is suspected to be on an old Discord Android client".to_owned(),
        Some(text) if ahead => format!("This user's clock is {text} ahead."),
        Some(text) => format!("This message was sent with a delay of {text}."),
    };
    if delta_text.is_some() && is_discord_kotlin {
        tooltip.push_str(" User is suspected to be on an old Discord Android client.");
    }

    Some(LatencyInfo {
        delta_text,
        ahead,
        fill,
        discord_kotlin: is_discord_kotlin,
        tooltip,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snowflake_at(offset_ms: u64) -> u64 {
        offset_ms << 22
    }

    #[test]
    fn computes_delay_ahead_clock_and_kotlin_detection() {
        let base = 1_000_000_000u64;
        let msg = snowflake_at(base + 3_200);
        let nonce = snowflake_at(base).to_string();
        let info = compute(msg, Some(&nonce), 10, Some(20), false, &Options::default()).unwrap();
        assert_eq!(info.delta_text.as_deref(), Some("3 seconds"));
        assert!(!info.ahead);
        assert_eq!(
            info.fill,
            [FillTone::Warning, FillTone::Warning, FillTone::Muted]
        );
        assert_eq!(
            info.tooltip,
            "This message was sent with a delay of 3 seconds."
        );

        let high = snowflake_at(base + 5_000);
        let high_info =
            compute(high, Some(&nonce), 10, Some(20), false, &Options::default()).unwrap();
        assert_eq!(
            high_info.fill,
            [FillTone::Danger, FillTone::Muted, FillTone::Muted]
        );

        let ignored = compute(
            high,
            Some(&nonce),
            20,
            Some(20),
            false,
            &Options {
                ignore_self: true,
                ..Options::default()
            },
        );
        assert!(ignored.is_none());

        let kotlin_nonce = snowflake_at(base + DISCORD_KT_DELAY_MS as u64).to_string();
        let kotlin_info = compute(
            snowflake_at(base),
            Some(&kotlin_nonce),
            10,
            Some(20),
            false,
            &Options::default(),
        )
        .unwrap();
        assert!(kotlin_info.discord_kotlin);
        assert_eq!(
            kotlin_info.fill,
            [FillTone::Positive, FillTone::Positive, FillTone::Muted]
        );
    }

    #[test]
    fn formats_units_with_and_without_milliseconds() {
        assert_eq!(format_delta(125_040, false), "2 minutes and 5 seconds");
        assert_eq!(
            format_delta(125_040, true),
            "2 minutes 5 seconds and 40 milliseconds"
        );
    }
}
