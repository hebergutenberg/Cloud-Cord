//! UrlHighlighter (`src/equicordplugins/urlHighlighter`, GPL-3.0-or-later):
//! highlights URLs matching configurable glob patterns with custom colors and bold style.

use gpui::{Hsla, Rgba};
use regex::{Regex, RegexBuilder};
use serde_json::Value;

#[derive(Clone, Debug)]
pub(crate) struct CompiledPattern {
    pub regex: Regex,
    pub color: Hsla,
}

pub(crate) fn parse_hex_color(raw: &str) -> Hsla {
    let trimmed = raw.trim().strip_prefix('#').unwrap_or(raw.trim());
    let parsed = u32::from_str_radix(trimmed, 16).ok();
    let (r, g, b) = if trimmed.len() == 6
        && let Some(val) = parsed
    {
        (
            ((val >> 16) & 0xff) as u8,
            ((val >> 8) & 0xff) as u8,
            (val & 0xff) as u8,
        )
    } else {
        (0xeb, 0x73, 0x96)
    };
    Rgba {
        r: f32::from(r) / 255.0,
        g: f32::from(g) / 255.0,
        b: f32::from(b) / 255.0,
        a: 1.0,
    }
    .into()
}

pub(crate) fn compile_glob(glob: &str) -> Option<Regex> {
    let trimmed = glob.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut regex_src = String::with_capacity(trimmed.len() * 2);
    for ch in trimmed.chars() {
        match ch {
            '*' => regex_src.push_str(".*"),
            '?' => regex_src.push('.'),
            '.' | '+' | '^' | '$' | '{' | '}' | '(' | ')' | '|' | '[' | ']' | '\\' => {
                regex_src.push('\\');
                regex_src.push(ch);
            }
            other => regex_src.push(other),
        }
    }
    RegexBuilder::new(&regex_src)
        .case_insensitive(true)
        .build()
        .ok()
}

pub(crate) fn parse_patterns(value: &Value) -> Vec<CompiledPattern> {
    let Some(arr) = value.as_array() else {
        return Vec::new();
    };
    arr.iter()
        .filter_map(|item| {
            let obj = item.as_object()?;
            let pattern = obj.get("pattern")?.as_str()?.trim();
            let regex = compile_glob(pattern)?;
            let color_raw = obj
                .get("color")
                .and_then(Value::as_str)
                .unwrap_or("#eb7396");
            Some(CompiledPattern {
                regex,
                color: parse_hex_color(color_raw),
            })
        })
        .collect()
}

pub(crate) fn match_url(url: &str, patterns: &[CompiledPattern]) -> Option<Hsla> {
    patterns
        .iter()
        .find(|entry| entry.regex.is_match(url))
        .map(|entry| entry.color)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn compiles_globs_case_insensitively_and_picks_first_color() {
        let pats = parse_patterns(&json!([
            { "pattern": "*.rust-lang.org/*", "color": "#ff5500" },
            { "pattern": "https://example.com/?", "color": "#00ff00" }
        ]));
        assert_eq!(pats.len(), 2);
        assert_eq!(
            match_url("https://doc.RUST-LANG.org/std", &pats),
            Some(parse_hex_color("#ff5500"))
        );
        assert_eq!(
            match_url("https://example.com/a", &pats),
            Some(parse_hex_color("#00ff00"))
        );
        assert_eq!(match_url("https://other.invalid/", &pats), None);
    }
}
