//! Moyai (`src/equicordplugins/moyai/index.ts`, GPL-3.0-or-later):
//! detects moyai emoji occurrences in message text, reactions, and voice effects.

pub(crate) const MOYAI_URL: &str =
    "https://github.com/Equicord/Equibored/raw/main/sounds/moyai/moyai.mp3";
pub(crate) const MOYAI_URL_HD: &str =
    "https://github.com/Equicord/Equibored/raw/main/sounds/moyai/moyai.wav";

pub(crate) fn sound_source(quality: &str) -> (&'static str, &'static str) {
    if quality.eq_ignore_ascii_case("HD") {
        (MOYAI_URL_HD, "moyai-hd.wav")
    } else {
        (MOYAI_URL, "moyai.mp3")
    }
}

pub(crate) fn is_moyai_emoji_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    name == "\u{1f5ff}" || lower.contains("moyai") || lower.contains("moai")
}

/// Counts `🗿` plus custom `:moyai:` / `:moai:` animated or static tokens in message text (capped at 10).
pub(crate) fn count_moyais(content: &str) -> usize {
    let normalized = content.replace('\u{fe0f}', "");
    let raw_count = normalized.matches('\u{1f5ff}').count();
    let custom_count = normalized
        .split_whitespace()
        .filter(|tok| tok.starts_with("<:") || tok.starts_with("<a:"))
        .filter(|tok| {
            let lower = tok.to_ascii_lowercase();
            lower.contains(":moyai:") || lower.contains(":moai:")
        })
        .count();
    raw_count.saturating_add(custom_count).min(10)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_unicode_and_custom_moyai_tokens() {
        assert_eq!(count_moyais("\u{1f5ff}\u{1f5ff} <:moyai:123456> hello"), 3);
        assert!(is_moyai_emoji_name("Moyai"));
        assert!(!is_moyai_emoji_name("thumbsup"));
        assert!(sound_source("HD").0.ends_with(".wav"));
    }
}
