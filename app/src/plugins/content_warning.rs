//! ContentWarning (Equicord `src/equicordplugins/contentWarning`, GPL-3.0-or-later):
//! literal trigger-word matching for message blurring.

use serde_json::Value;

/// Extracts non-empty trigger words from `ContentWarning`'s `flagged` list or legacy string arrays.
pub(crate) fn words_from_value(value: &Value) -> Vec<String> {
    let Some(items) = value.as_array() else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| {
            item.as_str()
                .or_else(|| item["word"].as_str())
                .map(str::to_owned)
        })
        .filter(|word| !word.is_empty())
        .collect()
}

/// Returns `true` when `content` contains any non-empty literal trigger phrase.
pub(crate) fn matches_any(content: &str, words: &[String]) -> bool {
    if content.is_empty() {
        return false;
    }
    words
        .iter()
        .filter(|word| !word.is_empty())
        .any(|word| content.contains(word.as_str()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn extracts_and_matches_trigger_words() {
        let words = words_from_value(&json!([
            {"word": "spoiler"},
            {"word": ""},
            "arachnid"
        ]));
        assert_eq!(words, ["spoiler", "arachnid"]);
        assert!(matches_any("major spoiler ahead", &words));
        assert!(matches_any("tiny arachnid here", &words));
        assert!(!matches_any("completely safe", &words));
        assert!(!matches_any("anything", &[]));
    }
}
