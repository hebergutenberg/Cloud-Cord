//! ToneIndicators (`src/equicordplugins/toneIndicators`, GPL-3.0-or-later):
//! detects default and custom tone tags like `/srs` and `/gen` in message text.

use std::collections::BTreeMap;

pub(crate) const DEFAULT_INDICATORS: &[(&str, &str)] = &[
    ("j", "Joking"),
    ("hj", "Half Joking"),
    ("s", "Sarcastic"),
    ("_sarc", "Sarcastic"),
    ("gen", "Genuine"),
    ("_g", "Genuine"),
    ("genq", "Genuine Question"),
    ("_gq", "Genuine Question"),
    ("srs", "Serious"),
    ("nsrs", "Non-Serious"),
    ("pos", "Positive Connotation"),
    ("_pc", "Positive Connotation"),
    ("neu", "Neutral Connotation"),
    ("neg", "Negative Connotation"),
    ("_nc", "Negative Connotation"),
    ("p", "Platonic"),
    ("r", "Romantic"),
    ("a", "Alterous"),
    ("c", "Copypasta"),
    ("l", "Lyrics"),
    ("_ly", "Lyrics"),
    ("lh", "Light-Hearted"),
    ("nm", "Not Mad"),
    ("lu", "A Little Upset"),
    ("nbh", "Not Directed At Anybody Here"),
    ("nay", "Not Directed At You"),
    ("ay", "Directed At You"),
    ("nsb", "Not Subtweeting"),
    ("x", "Sexual Intent"),
    ("_sx", "Sexual Intent"),
    ("nx", "Non-Sexual Intent"),
    ("_nsx", "Non-Sexual Intent"),
    ("rh", "Rhetorical Question"),
    ("_rt", "Rhetorical Question"),
    ("t", "Teasing"),
    ("ij", "Inside Joke"),
    ("m", "Metaphorically"),
    ("li", "Literally"),
    ("hyp", "Hyperbole"),
    ("ex", "Exaggeration"),
    ("f", "Fake"),
    ("q", "Quote"),
    ("th", "Threat"),
    ("cb", "Clickbait"),
    ("ref", "Reference"),
    ("nf", "Not Forced"),
    ("nbr", "Not Being Rude"),
    ("ot", "Off-Topic"),
    ("nj", "Not Joking"),
    ("naj", "Not A Joke"),
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ToneSegment<'a> {
    Plain(&'a str),
    Indicator { raw: &'a str, meaning: String },
}

pub(crate) fn parse_custom_indicators(raw: &str) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for entry in raw.split(';') {
        let Some((key, val)) = entry.split_once('=') else {
            continue;
        };
        let key = key.trim().to_ascii_lowercase();
        let val = val.trim();
        if !key.is_empty() && !val.is_empty() {
            map.insert(key, val.to_owned());
        }
    }
    map
}

pub(crate) fn lookup_indicator(tag: &str, custom: &BTreeMap<String, String>) -> Option<String> {
    let lower = tag.to_ascii_lowercase();
    if let Some(val) = custom
        .get(&lower)
        .or_else(|| custom.get(&format!("_{lower}")))
    {
        return Some(val.clone());
    }
    let alias = format!("_{lower}");
    DEFAULT_INDICATORS
        .iter()
        .find(|(k, _)| *k == lower || *k == alias)
        .map(|(_, v)| (*v).to_owned())
}

fn is_token_boundary_after(rest: &str, after: usize) -> bool {
    let Some(ch) = rest[after..].chars().next() else {
        return true;
    };
    if ch.is_whitespace() {
        return true;
    }
    // Avoid sed commands (`s/old/new`) when prefix is `/`.
    !ch.is_alphanumeric() && ch != '_' && ch != '/'
}

/// Splits `text` into plain spans and matched tone indicator tags with descriptions.
pub(crate) fn split_tone_segments<'a>(
    text: &'a str,
    prefix: &str,
    custom_raw: &str,
) -> Vec<ToneSegment<'a>> {
    let prefix = if prefix.is_empty() { "/" } else { prefix };
    let custom = parse_custom_indicators(custom_raw);
    let mut out = Vec::new();
    let mut cursor = 0;
    let mut idx = 0;

    while idx < text.len() {
        let before_ok = idx == 0
            || text[..idx]
                .chars()
                .next_back()
                .is_some_and(char::is_whitespace);
        if before_ok && text[idx..].starts_with(prefix) {
            let tag_start = idx + prefix.len();
            let rest = &text[tag_start..];
            let word_len = rest
                .char_indices()
                .take_while(|(_, c)| c.is_alphanumeric() || *c == '_')
                .last()
                .map_or(0, |(i, c)| i + c.len_utf8());
            if word_len > 0 && is_token_boundary_after(rest, word_len) {
                let word = &rest[..word_len];
                if let Some(meaning) = lookup_indicator(word, &custom) {
                    if idx > cursor {
                        out.push(ToneSegment::Plain(&text[cursor..idx]));
                    }
                    let end = tag_start + word_len;
                    out.push(ToneSegment::Indicator {
                        raw: &text[idx..end],
                        meaning,
                    });
                    idx = end;
                    cursor = end;
                    continue;
                }
            }
        }
        idx += text[idx..].chars().next().map_or(1, char::len_utf8);
    }
    if cursor < text.len() {
        out.push(ToneSegment::Plain(&text[cursor..]));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_builtin_and_custom_indicators_and_ignores_sed() {
        let segs = split_tone_segments("hello /srs! and /jk", "/", "jk=Just Kidding");
        assert_eq!(segs.len(), 4);
        assert_eq!(
            segs[1],
            ToneSegment::Indicator {
                raw: "/srs",
                meaning: "Serious".into()
            }
        );
        assert_eq!(
            segs[3],
            ToneSegment::Indicator {
                raw: "/jk",
                meaning: "Just Kidding".into()
            }
        );

        let sed = split_tone_segments("s/j/serious/", "/", "");
        assert_eq!(sed, vec![ToneSegment::Plain("s/j/serious/")]);
    }
}
