//! ChannelBadges (`src/equicordplugins/channelBadges`, GPL-3.0-or-later):
//! resolves channel type and flag badges shown next to sidebar channels.

/// Synthetic IDs matching upstream Equicord `ChannelBadges` condition badges.
pub(crate) const NSFW_BADGE_ID: u64 = 6100;
pub(crate) const LOCKED_BADGE_ID: u64 = 6101;
pub(crate) const RULES_BADGE_ID: u64 = 6102;
pub(crate) const UNKNOWN_BADGE_ID: u64 = u64::MAX;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct BadgeSpec {
    pub type_id: u64,
    pub enabled: bool,
    pub label: String,
    pub color: String,
    pub default_label: &'static str,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ResolvedBadge {
    pub id: u64,
    pub label: String,
    pub tooltip: String,
    pub rgb: Option<[u8; 3]>,
}

/// Parses `#RGB`, `#RRGGBB`, `RGB`, or `RRGGBB` hex colors.
pub(crate) fn parse_hex_color(raw: &str) -> Option<[u8; 3]> {
    let hex = raw.trim().strip_prefix('#').unwrap_or_else(|| raw.trim());
    let hex = hex
        .strip_prefix("0x")
        .or_else(|| hex.strip_prefix("0X"))
        .unwrap_or(hex);
    match hex.len() {
        3 => {
            let mut bytes = hex.bytes();
            let nibble = |b: u8| -> Option<u8> {
                let d = (b as char).to_digit(16)? as u8;
                Some(d * 17)
            };
            Some([
                nibble(bytes.next()?)?,
                nibble(bytes.next()?)?,
                nibble(bytes.next()?)?,
            ])
        }
        6 | 8 => {
            let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
            let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
            let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
            Some([r, g, b])
        }
        _ => None,
    }
}

/// Computes the channel badges to render according to `oneBadgePerChannel`, condition flags, and per-type specs.
pub(crate) fn resolve_badges(
    channel_type: u64,
    is_locked: bool,
    is_nsfw: bool,
    is_rules: bool,
    one_badge_per_channel: bool,
    specs: &[BadgeSpec],
) -> Vec<ResolvedBadge> {
    let find_spec = |type_id: u64| -> Option<&BadgeSpec> {
        specs
            .iter()
            .find(|spec| spec.type_id == type_id)
            .or_else(|| specs.iter().find(|spec| spec.type_id == UNKNOWN_BADGE_ID))
    };

    let Some(type_spec) = find_spec(channel_type) else {
        return Vec::new();
    };
    if !type_spec.enabled {
        return Vec::new();
    }

    let make_badge = |spec: &BadgeSpec, id: u64, tooltip: String| -> ResolvedBadge {
        let label = if spec.label.trim().is_empty() {
            spec.default_label.to_owned()
        } else {
            spec.label.clone()
        };
        ResolvedBadge {
            id,
            label,
            tooltip,
            rgb: parse_hex_color(&spec.color),
        }
    };

    let conditions = [
        (LOCKED_BADGE_ID, is_locked, "This channel is locked."),
        (NSFW_BADGE_ID, is_nsfw, "This channel is marked as NSFW."),
        (
            RULES_BADGE_ID,
            is_rules,
            "This channel is the server rules channel.",
        ),
    ];

    let mut out = Vec::new();
    if one_badge_per_channel {
        for &(cond_id, active, tooltip) in &conditions {
            if active
                && let Some(spec) = find_spec(cond_id)
                && spec.enabled
            {
                out.push(make_badge(spec, cond_id, tooltip.to_owned()));
                return out;
            }
        }
        let tip = if type_spec.label.trim().is_empty() {
            type_spec.default_label.to_owned()
        } else {
            type_spec.label.clone()
        };
        out.push(make_badge(type_spec, channel_type, tip));
        return out;
    }

    for &(cond_id, active, tooltip) in &conditions {
        if active
            && let Some(spec) = find_spec(cond_id)
            && spec.enabled
        {
            out.push(make_badge(spec, cond_id, tooltip.to_owned()));
        }
    }
    let tip = if type_spec.label.trim().is_empty() {
        type_spec.default_label.to_owned()
    } else {
        type_spec.label.clone()
    };
    out.push(make_badge(type_spec, channel_type, tip));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_specs() -> Vec<BadgeSpec> {
        vec![
            BadgeSpec {
                type_id: 0,
                enabled: true,
                label: "Text".into(),
                color: String::new(),
                default_label: "Text",
            },
            BadgeSpec {
                type_id: LOCKED_BADGE_ID,
                enabled: true,
                label: "Locked".into(),
                color: "#ed4245".into(),
                default_label: "Locked",
            },
            BadgeSpec {
                type_id: NSFW_BADGE_ID,
                enabled: true,
                label: "NSFW".into(),
                color: "#f0b232".into(),
                default_label: "NSFW",
            },
            BadgeSpec {
                type_id: RULES_BADGE_ID,
                enabled: true,
                label: "Rules".into(),
                color: String::new(),
                default_label: "Rules",
            },
            BadgeSpec {
                type_id: UNKNOWN_BADGE_ID,
                enabled: true,
                label: "Unknown".into(),
                color: String::new(),
                default_label: "Unknown",
            },
        ]
    }

    #[test]
    fn parses_short_and_long_hex_colors() {
        assert_eq!(parse_hex_color("#fff"), Some([255, 255, 255]));
        assert_eq!(parse_hex_color("#5865f2"), Some([88, 101, 242]));
        assert_eq!(parse_hex_color("invalid"), None);
    }

    #[test]
    fn honors_one_badge_per_channel_and_conditions() {
        let specs = sample_specs();
        let multi = resolve_badges(0, true, true, false, false, &specs);
        assert_eq!(multi.len(), 3);
        assert_eq!(multi[0].label, "Locked");
        assert_eq!(multi[0].rgb, Some([237, 66, 69]));
        assert_eq!(multi[1].label, "NSFW");
        assert_eq!(multi[2].label, "Text");

        let single = resolve_badges(0, false, true, true, true, &specs);
        assert_eq!(single.len(), 1);
        assert_eq!(single[0].label, "NSFW");

        let plain_single = resolve_badges(0, false, false, false, true, &specs);
        assert_eq!(plain_single.len(), 1);
        assert_eq!(plain_single[0].label, "Text");
    }
}
