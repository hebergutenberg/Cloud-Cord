//! HopOn (`src/equicordplugins/hopOn`, GPL-3.0-or-later):
//! matches incoming message content in the open channel against a case-insensitive regex.

use regex::{Regex, RegexBuilder};

pub(crate) fn compile_trigger(pattern: &str) -> Option<Regex> {
    let trimmed = pattern.trim();
    if trimmed.is_empty() {
        return None;
    }
    RegexBuilder::new(trimmed)
        .case_insensitive(true)
        .build()
        .ok()
}

pub(crate) fn message_matches(content: &str, pattern: &str) -> bool {
    compile_trigger(pattern).is_some_and(|re| re.is_match(content))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_case_insensitively_and_rejects_bad_regex() {
        assert!(message_matches(
            "hey HOP ON fn right now",
            "hop on (?:fortnite|fn)"
        ));
        assert!(!message_matches("hello world", "hop on (?:fortnite|fn)"));
        assert!(!message_matches("test", "("));
        assert!(!message_matches("test", ""));
    }
}
