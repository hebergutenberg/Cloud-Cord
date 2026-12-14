//! TalkInReverse (Equicord `src/equicordplugins/talkInReverse`, GPL-3.0-or-later):
//! reverses outgoing message characters when toggled active in the composer toolbar.

/// Reverses Unicode scalar characters matching upstream `split("").reverse().join("")`.
pub(crate) fn reverse_message(content: &str) -> String {
    content.chars().rev().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reverses_outgoing_text() {
        assert_eq!(reverse_message("hello world!"), "!dlrow olleh");
        assert_eq!(reverse_message(""), "");
    }
}
