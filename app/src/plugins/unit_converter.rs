//! UnitConverter (Equicord `src/equicordplugins/unitConverter`, GPL-3.0-or-later):
//! converts metric units to imperial or imperial units to metric inside a message string.

use regex::{Captures, Regex};
use std::sync::OnceLock;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TargetUnits {
    Imperial,
    Metric,
}

impl TargetUnits {
    pub(crate) fn from_setting(raw: &str) -> Self {
        if raw.eq_ignore_ascii_case("metric") {
            Self::Metric
        } else {
            Self::Imperial
        }
    }
}

fn replace_all_with<F>(text: &str, re: &Regex, mut replace_fn: F) -> String
where
    F: FnMut(&Captures<'_>, usize, usize) -> Option<String>,
{
    let mut out = String::with_capacity(text.len());
    let mut last = 0usize;
    for caps in re.captures_iter(text) {
        let Some(m) = caps.get(0) else {
            continue;
        };
        if m.start() < last {
            continue;
        }
        if let Some(replacement) = replace_fn(&caps, m.start(), m.end()) {
            out.push_str(&text[last..m.start()]);
            out.push_str(&replacement);
            last = m.end();
        }
    }
    out.push_str(&text[last..]);
    out
}

fn ends_word(text: &str, end: usize) -> bool {
    !text[end..]
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn starts_after_digit(text: &str, start: usize) -> bool {
    text[..start]
        .chars()
        .next_back()
        .is_some_and(|c| c.is_ascii_digit() || c == '.')
}

/// Converts measurements in `message` toward `target` units.
pub(crate) fn convert(message: &str, target: TargetUnits) -> String {
    match target {
        TargetUnits::Imperial => metric_to_imperial(message),
        TargetUnits::Metric => imperial_to_metric(message),
    }
}

fn metric_to_imperial(input: &str) -> String {
    static RE_KMH: OnceLock<Regex> = OnceLock::new();
    static RE_C: OnceLock<Regex> = OnceLock::new();
    static RE_CM: OnceLock<Regex> = OnceLock::new();
    static RE_KM: OnceLock<Regex> = OnceLock::new();
    static RE_M: OnceLock<Regex> = OnceLock::new();
    static RE_KG: OnceLock<Regex> = OnceLock::new();
    static RE_G: OnceLock<Regex> = OnceLock::new();

    let kmh = RE_KMH.get_or_init(|| {
        Regex::new(r"(?i)(\d+(?:\.\d+)?) ?(?:km/h|kmph|kph|kilometers?/?h)").unwrap()
    });
    let mut text = replace_all_with(input, kmh, |caps, start, end| {
        if starts_after_digit(input, start) || !ends_word(input, end) {
            return None;
        }
        let val: f64 = caps[1].parse().ok()?;
        Some(format!("{:.2}mph", val / 1.609))
    });

    let celsius = RE_C.get_or_init(|| Regex::new(r"(?i)(-?\d+(?:\.\d+)?)\s?°?c").unwrap());
    let cur = text.clone();
    text = replace_all_with(&cur, celsius, |caps, start, end| {
        if starts_after_digit(&cur, start) || !ends_word(&cur, end) {
            return None;
        }
        let val: f64 = caps[1].parse().ok()?;
        Some(format!("{:.2}°F", val * (9.0 / 5.0) + 32.0))
    });

    let cm = RE_CM.get_or_init(|| Regex::new(r"(?i)(\d+(?:\.\d+)?) ?(?:cm|centimeters?)").unwrap());
    let cur = text.clone();
    text = replace_all_with(&cur, cm, |caps, start, end| {
        if starts_after_digit(&cur, start) || !ends_word(&cur, end) {
            return None;
        }
        let val: f64 = caps[1].parse().ok()?;
        Some(format!("{:.2}in", val / 2.54))
    });

    let km =
        RE_KM.get_or_init(|| Regex::new(r"(?i)(\d+(?:\.\d+)?) ?(?:kms?|kilometers?)").unwrap());
    let cur = text.clone();
    text = replace_all_with(&cur, km, |caps, start, end| {
        if starts_after_digit(&cur, start) || !ends_word(&cur, end) {
            return None;
        }
        let val: f64 = caps[1].parse().ok()?;
        Some(format!("{:.2}mi", val / 1.609))
    });

    let meters = RE_M.get_or_init(|| Regex::new(r"(?i)(\d+(?:\.\d+)?) ?(?:meters?|m)").unwrap());
    let cur = text.clone();
    text = replace_all_with(&cur, meters, |caps, start, end| {
        if starts_after_digit(&cur, start) || !ends_word(&cur, end) {
            return None;
        }
        let val: f64 = caps[1].parse().ok()?;
        let feet = (val * 3.281 * 100.0).round() / 100.0;
        let whole = feet.floor();
        let rem_in = (feet - whole) * 12.0;
        if rem_in.abs() < 1e-6 {
            Some(format!("{whole:.0}ft"))
        } else {
            Some(format!("{whole:.0}ft{rem_in:.2}in"))
        }
    });

    let kg =
        RE_KG.get_or_init(|| Regex::new(r"(?i)(\d+(?:\.\d+)?) ?(?:kg|kilo(?:gram)?s?)").unwrap());
    let cur = text.clone();
    text = replace_all_with(&cur, kg, |caps, start, end| {
        if starts_after_digit(&cur, start) || !ends_word(&cur, end) {
            return None;
        }
        let val: f64 = caps[1].parse().ok()?;
        Some(format!("{:.2}lb(s)", val * 2.205))
    });

    let grams = RE_G.get_or_init(|| Regex::new(r"(?i)(\d+(?:\.\d+)?) ?(?:grams?|g)").unwrap());
    let cur = text.clone();
    text = replace_all_with(&cur, grams, |caps, start, end| {
        if starts_after_digit(&cur, start) || !ends_word(&cur, end) {
            return None;
        }
        let val: f64 = caps[1].parse().ok()?;
        Some(format!("{:.2}oz(s)", val / 28.35))
    });

    text
}

fn imperial_to_metric(input: &str) -> String {
    static RE_MPH: OnceLock<Regex> = OnceLock::new();
    static RE_F: OnceLock<Regex> = OnceLock::new();
    static RE_FTIN_MARK: OnceLock<Regex> = OnceLock::new();
    static RE_FTIN_WORD: OnceLock<Regex> = OnceLock::new();
    static RE_FT_WORD: OnceLock<Regex> = OnceLock::new();
    static RE_IN_WORD: OnceLock<Regex> = OnceLock::new();
    static RE_LBS_OZ: OnceLock<Regex> = OnceLock::new();
    static RE_LBS: OnceLock<Regex> = OnceLock::new();
    static RE_OZ: OnceLock<Regex> = OnceLock::new();

    let mph = RE_MPH.get_or_init(|| Regex::new(r"(?i)(\d+(?:\.\d+)?) ?(?:m(?:p|/)h)").unwrap());
    let mut text = replace_all_with(input, mph, |caps, start, end| {
        if starts_after_digit(input, start) || !ends_word(input, end) {
            return None;
        }
        let val: f64 = caps[1].parse().ok()?;
        Some(format!("{:.2}km/h", val * 1.609))
    });

    let ftin_mark =
        RE_FTIN_MARK.get_or_init(|| Regex::new(r#"(\d+)' ?(\d+(?:\.\d+)?)(?:"|'')?"#).unwrap());
    let cur = text.clone();
    text = replace_all_with(&cur, ftin_mark, |caps, start, _| {
        if starts_after_digit(&cur, start) {
            return None;
        }
        let ft: f64 = caps[1].parse().ok()?;
        let inches: f64 = caps[2].parse().ok()?;
        Some(format!("{:.2}m", ft / 3.281 + inches / 39.37))
    });

    let ftin_word = RE_FTIN_WORD.get_or_init(|| {
        Regex::new(r"(?i)(\d+) *(?:f(?:ee|oo)?t) *(\d+(?:\.\d+)?) *(?:in(?:ches?)?)").unwrap()
    });
    let cur = text.clone();
    text = replace_all_with(&cur, ftin_word, |caps, start, end| {
        if starts_after_digit(&cur, start) || !ends_word(&cur, end) {
            return None;
        }
        let ft: f64 = caps[1].parse().ok()?;
        let inches: f64 = caps[2].parse().ok()?;
        Some(format!("{:.2}m", ft / 3.281 + inches / 39.37))
    });

    let ft_word =
        RE_FT_WORD.get_or_init(|| Regex::new(r"(?i)(\d+(?:\.\d+)?) *(?:f(?:ee)?t)").unwrap());
    let cur = text.clone();
    text = replace_all_with(&cur, ft_word, |caps, start, end| {
        if starts_after_digit(&cur, start) || !ends_word(&cur, end) {
            return None;
        }
        let ft: f64 = caps[1].parse().ok()?;
        Some(format!("{:.2}m", ft / 3.281))
    });

    let in_word =
        RE_IN_WORD.get_or_init(|| Regex::new(r"(?i)(\d+(?:\.\d+)?) *(?:in(?:ches?)?)").unwrap());
    let cur = text.clone();
    text = replace_all_with(&cur, in_word, |caps, start, end| {
        if starts_after_digit(&cur, start) || !ends_word(&cur, end) {
            return None;
        }
        let inches: f64 = caps[1].parse().ok()?;
        Some(format!("{:.2}cm", inches * 2.54))
    });

    let lbs_oz = RE_LBS_OZ.get_or_init(|| {
        Regex::new(r"(?i)(\d+(?:\.\d+)?) *(?:lbs?|pounds?) *(\d+(?:\.\d+)?) *(?:ozs?|ounces?)")
            .unwrap()
    });
    let cur = text.clone();
    text = replace_all_with(&cur, lbs_oz, |caps, start, end| {
        if starts_after_digit(&cur, start) || !ends_word(&cur, end) {
            return None;
        }
        let lbs: f64 = caps[1].parse().ok()?;
        let oz: f64 = caps[2].parse().ok()?;
        Some(format!("{:.2}kg", lbs / 2.205 + oz / 35.274))
    });

    let lbs = RE_LBS.get_or_init(|| Regex::new(r"(?i)(\d+(?:\.\d+)?) *(?:lbs?|pounds?)").unwrap());
    let cur = text.clone();
    text = replace_all_with(&cur, lbs, |caps, start, end| {
        if starts_after_digit(&cur, start) || !ends_word(&cur, end) {
            return None;
        }
        let lbs: f64 = caps[1].parse().ok()?;
        Some(format!("{:.2}kg", lbs / 2.205))
    });

    let oz = RE_OZ.get_or_init(|| Regex::new(r"(?i)(\d+(?:\.\d+)?) ?(?:ounces?|oz)").unwrap());
    let cur = text.clone();
    text = replace_all_with(&cur, oz, |caps, start, end| {
        if starts_after_digit(&cur, start) || !ends_word(&cur, end) {
            return None;
        }
        let oz: f64 = caps[1].parse().ok()?;
        Some(format!("{:.2}g", oz * 28.35))
    });

    let fahr = RE_F.get_or_init(|| Regex::new(r"(?i)(-?\d+(?:\.\d+)?)°?f").unwrap());
    let cur = text.clone();
    text = replace_all_with(&cur, fahr, |caps, start, end| {
        if starts_after_digit(&cur, start) || !ends_word(&cur, end) {
            return None;
        }
        let val: f64 = caps[1].parse().ok()?;
        Some(format!("{:.2}°C", (val - 32.0) * (5.0 / 9.0)))
    });

    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_metric_to_imperial_and_back() {
        assert_eq!(
            convert("20°C and 100 km/h", TargetUnits::Imperial),
            "68.00°F and 62.15mph"
        );
        assert_eq!(
            convert("68°F and 100 mph", TargetUnits::Metric),
            "20.00°C and 160.90km/h"
        );
        assert_eq!(convert("10 inches", TargetUnits::Metric), "25.40cm");
        assert_eq!(convert("100 g", TargetUnits::Imperial), "3.53oz(s)");
    }
}
