//! EquiTweaks pure helpers: auto-correct case matching and boundary detection
//! (Equicord `src/equicordplugins/equiTweaks`, GPL-3.0-or-later).

use std::ops::Range;

pub const ID: &str = "EquiTweaks";

pub fn is_word_boundary_char(ch: char) -> bool {
    matches!(
        ch,
        ' ' | '\t' | '\n' | '\r' | '.' | ',' | '!' | '?' | ';' | ':' | ')' | ']' | '"' | '\''
    )
}

/// Returns the byte range of the whitespace/punctuation-delimited word ending at `end`,
/// ignoring mentions, URLs, code/punctuation-heavy tokens, and digits.
pub fn trailing_word_range(text: &str, end: usize) -> Option<Range<usize>> {
    let prefix = text.get(..end)?;
    let start = prefix
        .char_indices()
        .rev()
        .find(|&(_, ch)| ch.is_whitespace() || matches!(ch, '(' | '[' | '"' | '\n' | '\r'))
        .map_or(0, |(idx, ch)| idx + ch.len_utf8());
    let word = &prefix[start..];
    if word.len() < 2
        || word.len() > 40
        || word.contains("://")
        || word.starts_with('@')
        || word.starts_with('#')
        || word.starts_with('<')
        || !word.chars().all(|c| c.is_alphabetic() || c == '\'')
    {
        return None;
    }
    Some(start..end)
}

/// Applies the first spellcheck suggestion while preserving simple Title/UPPER casing when appropriate.
pub fn apply_suggestion_casing(original: &str, suggestion: &str) -> String {
    let sug = suggestion.trim();
    if sug.is_empty() || sug == original {
        return original.to_owned();
    }
    if original.chars().filter(|c| c.is_alphabetic()).count() > 1
        && original.chars().all(|c| !c.is_lowercase())
    {
        return sug.to_uppercase();
    }
    if original.chars().next().is_some_and(char::is_uppercase)
        && sug.chars().next().is_some_and(char::is_lowercase)
    {
        let mut chars = sug.chars();
        if let Some(first) = chars.next() {
            return format!("{}{}", first.to_uppercase(), chars.as_str());
        }
    }
    sug.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_trailing_alpha_word() {
        assert_eq!(trailing_word_range("hello wrld", 10), Some(6..10));
        assert_eq!(trailing_word_range("teh", 3), Some(0..3));
        assert_eq!(trailing_word_range("https://example.com", 19), None);
        assert_eq!(trailing_word_range("<@1234>", 7), None);
        assert_eq!(trailing_word_range("a", 1), None);
    }

    #[test]
    fn preserves_casing_when_autocorrecting() {
        assert_eq!(apply_suggestion_casing("Teh", "the"), "The");
        assert_eq!(apply_suggestion_casing("TEH", "the"), "THE");
        assert_eq!(apply_suggestion_casing("teh", "the"), "the");
    }
}
