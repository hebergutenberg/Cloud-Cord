//! SplitLargeMessages (Equicord `src/equicordplugins/splitLargeMessages`, GPL-3.0-or-later):
//! pure UTF-16 chunk splitting, slowmode eligibility, and send-delay rules.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SplitMode {
    Characters,
    Spaces,
    Newlines,
}

impl SplitMode {
    pub(crate) fn from_setting(value: &str) -> Self {
        match value {
            "characters" => Self::Characters,
            "spaces" => Self::Spaces,
            _ => Self::Newlines,
        }
    }
}

/// Number of UTF-16 code units, matching Discord's message length limit.
pub(crate) fn utf16_len(text: &str) -> usize {
    text.encode_utf16().count()
}

/// Byte offset within `content` corresponding to at most `limit_utf16` UTF-16 code units,
/// always aligned on a UTF-8 char boundary and advancing by at least one char when non-empty.
fn byte_cap_for_utf16(content: &str, limit_utf16: usize) -> usize {
    let mut units = 0usize;
    let mut last_byte = 0usize;
    for (idx, ch) in content.char_indices() {
        let ch_units = ch.len_utf16();
        if units + ch_units > limit_utf16 {
            return if idx == 0 { ch.len_utf8() } else { idx };
        }
        units += ch_units;
        last_byte = idx + ch.len_utf8();
    }
    last_byte
}

fn find_split_index(content: &str, limit_utf16: usize, mode: SplitMode) -> usize {
    let cap = byte_cap_for_utf16(content, limit_utf16);
    if mode == SplitMode::Characters || cap >= content.len() {
        return cap;
    }
    let slice = &content[..cap];
    let primary = match mode {
        SplitMode::Newlines => '\n',
        SplitMode::Spaces => ' ',
        SplitMode::Characters => unreachable!(),
    };
    if let Some(pos) = slice.rfind(primary)
        && pos > 0
    {
        return pos + 1;
    }
    if mode == SplitMode::Newlines
        && let Some(pos) = slice.rfind(' ')
        && pos > 0
    {
        return pos + 1;
    }
    cap
}

/// Splits `content` into chunks of at most `limit_utf16` UTF-16 code units.
pub(crate) fn split_message(content: &str, limit_utf16: usize, mode: SplitMode) -> Vec<String> {
    if limit_utf16 < 1 {
        return Vec::new();
    }
    let mut chunks = Vec::new();
    let mut remaining = content;
    while utf16_len(remaining) > limit_utf16 {
        let idx = find_split_index(remaining, limit_utf16, mode);
        if idx == 0 {
            break;
        }
        chunks.push(remaining[..idx].to_owned());
        remaining = &remaining[idx..];
    }
    if !remaining.is_empty() {
        chunks.push(remaining.to_owned());
    }
    chunks
}

pub(crate) fn can_split_in_channel(
    rate_limit_secs: u64,
    can_bypass: bool,
    split_in_slowmode: bool,
    slowmode_max: u64,
) -> bool {
    if rate_limit_secs == 0 || can_bypass {
        return true;
    }
    split_in_slowmode && rate_limit_secs <= slowmode_max
}

pub(crate) fn send_delay_ms(send_delay_secs: f64, rate_limit_secs: u64, can_bypass: bool) -> u64 {
    let configured = (send_delay_secs.max(0.5) * 1000.0).round() as u64;
    if can_bypass || rate_limit_secs == 0 {
        configured
    } else {
        configured.max(rate_limit_secs.saturating_mul(1000).saturating_add(250))
    }
}

pub(crate) fn remaining_unsent(chunks: &[String], sent: usize) -> String {
    chunks.get(sent..).map(|s| s.concat()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_respect_newlines_spaces_character_limit_and_utf16_surrogates() {
        assert_eq!(
            split_message("alpha\nbeta\ngamma", 10, SplitMode::Newlines),
            vec!["alpha\n", "beta\ngamma"]
        );
        assert_eq!(
            split_message("one two three", 7, SplitMode::Newlines),
            vec!["one ", "two ", "three"]
        );
        assert_eq!(
            split_message("one two three", 7, SplitMode::Spaces),
            vec!["one ", "two ", "three"]
        );
        assert_eq!(
            split_message("one two three", 7, SplitMode::Characters),
            vec!["one two", " three"]
        );

        // Two-UTF16-unit emoji forces boundary respect.
        let emoji = "😀😀😀";
        assert_eq!(utf16_len(emoji), 6);
        let chunks = split_message(emoji, 4, SplitMode::Characters);
        assert_eq!(chunks, vec!["😀😀", "😀"]);
        assert!(chunks.iter().all(|c| utf16_len(c) <= 4));
    }

    #[test]
    fn slowmode_gate_and_delay_match_original() {
        assert!(can_split_in_channel(0, false, false, 5));
        assert!(can_split_in_channel(120, true, false, 5));
        assert!(!can_split_in_channel(5, false, false, 5));
        assert!(can_split_in_channel(5, false, true, 5));
        assert!(!can_split_in_channel(6, false, true, 5));

        assert_eq!(send_delay_ms(1.0, 5, false), 5250);
        assert_eq!(send_delay_ms(1.0, 5, true), 1000);
        assert_eq!(send_delay_ms(8.0, 5, false), 8000);
        assert_eq!(
            remaining_unsent(&["a".into(), "b".into(), "c".into()], 1),
            "bc"
        );
    }
}
