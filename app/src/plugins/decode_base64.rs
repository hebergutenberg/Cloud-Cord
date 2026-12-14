//! DecodeBase64 (Equicord `src/equicordplugins/baseDecoder`, GPL-3.0-or-later):
//! finds Base64-encoded strings inside message content and decodes them as valid UTF-8 text.

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD};

/// One Base64 segment found in a message and its decoded UTF-8 text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DecodedMatch {
    pub encoded: String,
    pub decoded: String,
}

/// Scans `content` for Base64-encoded UTF-8 strings, preserving encounter order and skipping duplicates.
pub(crate) fn find_base64_strings(content: &str) -> Vec<DecodedMatch> {
    let mut matches = Vec::new();
    let mut seen = Vec::<String>::new();
    for raw_token in content.split_whitespace() {
        let token = trim_wrappers(raw_token);
        if token.len() < 4 || seen.iter().any(|known| known == token) {
            continue;
        }
        if let Some(decoded) = decode_utf8_token(token) {
            seen.push(token.to_owned());
            matches.push(DecodedMatch {
                encoded: token.to_owned(),
                decoded,
            });
        }
    }
    matches
}

fn trim_wrappers(token: &str) -> &str {
    token.trim_matches(|ch: char| {
        matches!(
            ch,
            '`' | '"' | '\'' | '(' | ')' | '[' | ']' | '{' | '}' | '<' | '>' | ',' | ';'
        )
    })
}

fn is_base64_alphabet(token: &str) -> bool {
    let bytes = token.as_bytes();
    if bytes.is_empty() {
        return false;
    }
    let body = token.trim_end_matches('=');
    let pad = bytes.len() - body.len();
    if pad > 2 || body.is_empty() {
        return false;
    }
    body.bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'-' | b'_'))
}

/// Decodes one token only when it looks like intentional Base64 encoding UTF-8 readable text.
pub(crate) fn decode_utf8_token(token: &str) -> Option<String> {
    if token.len() < 4 || !is_base64_alphabet(token) {
        return None;
    }
    // Skip pure decimal numbers and plain lowercase/uppercase short words unless explicitly padded (`=`).
    let has_padding = token.ends_with('=');
    if !has_padding && token.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if !has_padding && token.len() < 8 && token.bytes().all(|b| b.is_ascii_alphabetic()) {
        return None;
    }

    let bytes = decode_bytes(token)?;
    if bytes.is_empty() {
        return None;
    }
    let text = String::from_utf8(bytes).ok()?;
    if text
        .chars()
        .any(|ch| ch.is_control() && !matches!(ch, '\n' | '\r' | '\t'))
    {
        return None;
    }
    if !text.chars().any(|ch| !ch.is_whitespace()) {
        return None;
    }
    Some(text)
}

fn decode_bytes(token: &str) -> Option<Vec<u8>> {
    if token.contains('-') || token.contains('_') {
        if token.contains('=') {
            URL_SAFE.decode(token).ok()
        } else {
            URL_SAFE_NO_PAD.decode(token).ok()
        }
    } else if token.contains('=') {
        STANDARD.decode(token).ok()
    } else {
        STANDARD
            .decode(token)
            .or_else(|_| STANDARD_NO_PAD.decode(token))
            .ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_standard_and_urlsafe_base64_and_skips_plain_words() {
        let input = "hello world `SGVsbG8sIFdvcmxkIQ==` and aGVsbG8gd29ybGQ= 1234 invalid!";
        let found = find_base64_strings(input);
        assert_eq!(
            found,
            vec![
                DecodedMatch {
                    encoded: "SGVsbG8sIFdvcmxkIQ==".to_owned(),
                    decoded: "Hello, World!".to_owned(),
                },
                DecodedMatch {
                    encoded: "aGVsbG8gd29ybGQ=".to_owned(),
                    decoded: "hello world".to_owned(),
                },
            ]
        );
    }

    #[test]
    fn deduplicates_identical_tokens_and_rejects_control_bytes() {
        let binary = STANDARD.encode([0x00, 0x01, 0xff, 0xfe]);
        let valid = URL_SAFE_NO_PAD.encode("cloudcord-test");
        let text = format!("{binary} {valid} {valid}");
        let found = find_base64_strings(&text);
        assert_eq!(
            found,
            vec![DecodedMatch {
                encoded: valid,
                decoded: "cloudcord-test".to_owned(),
            }]
        );
    }
}
