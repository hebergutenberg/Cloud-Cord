//! Ingtoninator (`src/equicordplugins/ingtoninator`, GPL-3.0-or-later):
//! appends `-ington` to one random eligible non-URL word in outgoing messages.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct WordSpan {
    start: usize,
    end: usize,
}

fn is_legal(word: &str) -> bool {
    if word == "i" || word == "I" {
        return false;
    }
    let Some(last) = word.chars().next_back() else {
        return false;
    };
    !matches!(last.to_ascii_lowercase(), 'a' | 'e' | 'o' | 'u' | 'y')
}

fn ington_suffix(word_upper: &str) -> &'static str {
    if word_upper.ends_with("INGTON") {
        ""
    } else if word_upper.ends_with("INGTO") {
        "N"
    } else if word_upper.ends_with("INGT") {
        "ON"
    } else if word_upper.ends_with("ING") {
        "TON"
    } else if word_upper.ends_with("IN") {
        "GTON"
    } else if word_upper.ends_with('I') {
        "NGTON"
    } else {
        "INGTON"
    }
}

fn url_ranges(text: &str) -> Vec<(usize, usize)> {
    let mut ranges = Vec::new();
    for scheme in ["http://", "https://"] {
        let mut offset = 0usize;
        while let Some(pos) = text[offset..].find(scheme) {
            let start = offset + pos;
            let tail = &text[start..];
            let end_rel = tail.find(char::is_whitespace).unwrap_or(tail.len());
            if tail[..end_rel].contains('.') {
                ranges.push((start, start + end_rel));
            }
            offset = start + end_rel;
        }
    }
    ranges
}

fn collect_legal_words(text: &str) -> Vec<WordSpan> {
    let urls = url_ranges(text);
    let mut out = Vec::new();
    let mut in_word = false;
    let mut word_start = 0usize;
    for (idx, ch) in text.char_indices() {
        if ch.is_alphabetic() {
            if !in_word {
                in_word = true;
                word_start = idx;
            }
        } else if in_word {
            let end = idx;
            in_word = false;
            if !urls
                .iter()
                .any(|&(u0, u1)| word_start >= u0 && word_start < u1)
                && is_legal(&text[word_start..end])
            {
                out.push(WordSpan {
                    start: word_start,
                    end,
                });
            }
        }
    }
    if in_word {
        let end = text.len();
        if !urls
            .iter()
            .any(|&(u0, u1)| word_start >= u0 && word_start < u1)
            && is_legal(&text[word_start..end])
        {
            out.push(WordSpan {
                start: word_start,
                end,
            });
        }
    }
    out
}

pub(crate) fn transform_with<F>(text: &str, pick: F) -> String
where
    F: FnOnce(usize) -> usize,
{
    if text.trim().is_empty() {
        return text.to_owned();
    }
    let words = collect_legal_words(text);
    if words.is_empty() {
        return text.to_owned();
    }
    let chosen = words[pick(words.len()) % words.len()];
    let word = &text[chosen.start..chosen.end];
    let word_upper = word.to_uppercase();
    let is_upper = word == word_upper;
    let raw_suffix = ington_suffix(&word_upper);
    let suffix = if is_upper {
        raw_suffix.to_owned()
    } else {
        raw_suffix.to_ascii_lowercase()
    };
    let mut out = String::with_capacity(text.len() + suffix.len());
    out.push_str(&text[..chosen.end]);
    out.push_str(&suffix);
    out.push_str(&text[chosen.end..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suffixes_eligible_word_respects_vowels_i_ing_and_links() {
        assert_eq!(
            transform_with("I go to https://example.com/test", |_| 0),
            "I go to https://example.com/test"
        );
        assert_eq!(transform_with("coding", |_| 0), "codington");
        assert_eq!(transform_with("WHAT", |_| 0), "WHATINGTON");
        assert_eq!(transform_with("testing!", |_| 0), "testington!");
        assert_eq!(transform_with("ington", |_| 0), "ington");
    }
}
