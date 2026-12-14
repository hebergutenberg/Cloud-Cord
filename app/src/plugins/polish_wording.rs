//! PolishWording (Equicord `src/equicordplugins/polishWording`, GPL-3.0-or-later):
//! cleans up outgoing messages (apostrophes, contraction expansion, capitalization, punctuation, blocked words).

/// Options controlling outgoing text polishing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Options {
    pub quick_disable: bool,
    pub blocked_words: String,
    pub fix_apostrophes: bool,
    pub expand_contractions: bool,
    pub fix_capitalization: bool,
    pub fix_punctuation: bool,
    /// Percentage chance (0..=100) to add missing trailing punctuation.
    pub fix_punctuation_frequency: u8,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            quick_disable: false,
            blocked_words: String::new(),
            fix_apostrophes: true,
            expand_contractions: false,
            fix_capitalization: false,
            fix_punctuation: false,
            fix_punctuation_frequency: 100,
        }
    }
}

/// Applies enabled `PolishWording` transformations while keeping URLs, mentions, emojis, and code spans intact.
pub(crate) fn polish_message(content: &str, options: &Options, punctuation_roll: u8) -> String {
    if content.trim().is_empty() {
        return content.to_owned();
    }
    if options.quick_disable
        && let Some(stripped) = content.strip_prefix('\\')
    {
        return stripped.to_owned();
    }

    let blocked: Vec<String> = options
        .blocked_words
        .split(',')
        .map(|w| w.trim().to_ascii_lowercase())
        .filter(|w| !w.is_empty())
        .collect();

    let mut out = String::with_capacity(content.len() + 8);
    let segments = split_protected(content);
    let mut sentence_start = true;

    for segment in segments {
        if segment.protected {
            out.push_str(segment.text);
            sentence_start = segment.text.ends_with(['.', '!', '?', '\n']);
            continue;
        }
        let polished = polish_plain_segment(segment.text, options, &blocked, &mut sentence_start);
        out.push_str(&polished);
    }

    if options.fix_punctuation
        && options.fix_punctuation_frequency > 0
        && punctuation_roll < options.fix_punctuation_frequency
    {
        out = append_terminal_period(&out);
    }
    out
}

struct Segment<'a> {
    text: &'a str,
    protected: bool,
}

/// Splits `content` into editable text spans and protected code/link/Discord-markup spans.
fn split_protected(content: &str) -> Vec<Segment<'_>> {
    let mut out = Vec::new();
    let bytes = content.as_bytes();
    let mut idx = 0usize;
    let mut plain_start = 0usize;

    while idx < content.len() {
        let rest = &content[idx..];
        if rest.starts_with("```")
            && let Some(end_rel) = rest[3..].find("```")
        {
            if idx > plain_start {
                out.push(Segment {
                    text: &content[plain_start..idx],
                    protected: false,
                });
            }
            let end = idx + 3 + end_rel + 3;
            out.push(Segment {
                text: &content[idx..end],
                protected: true,
            });
            idx = end;
            plain_start = end;
            continue;
        }
        if bytes[idx] == b'`'
            && let Some(end_rel) = rest[1..].find('`')
        {
            if idx > plain_start {
                out.push(Segment {
                    text: &content[plain_start..idx],
                    protected: false,
                });
            }
            let end = idx + 1 + end_rel + 1;
            out.push(Segment {
                text: &content[idx..end],
                protected: true,
            });
            idx = end;
            plain_start = end;
            continue;
        }
        if (rest.starts_with("https://") || rest.starts_with("http://"))
            && let Some(len) = rest.find(char::is_whitespace).or(Some(rest.len()))
        {
            if idx > plain_start {
                out.push(Segment {
                    text: &content[plain_start..idx],
                    protected: false,
                });
            }
            let end = idx + len;
            out.push(Segment {
                text: &content[idx..end],
                protected: true,
            });
            idx = end;
            plain_start = end;
            continue;
        }
        if bytes[idx] == b'<'
            && matches!(bytes.get(idx + 1), Some(b'@' | b'#' | b':' | b'a' | b't'))
            && let Some(close) = rest.find('>')
            && !rest[..close].contains(char::is_whitespace)
        {
            if idx > plain_start {
                out.push(Segment {
                    text: &content[plain_start..idx],
                    protected: false,
                });
            }
            let end = idx + close + 1;
            out.push(Segment {
                text: &content[idx..end],
                protected: true,
            });
            idx = end;
            plain_start = end;
            continue;
        }
        idx += rest.chars().next().map_or(1, char::len_utf8);
    }

    if plain_start < content.len() {
        out.push(Segment {
            text: &content[plain_start..],
            protected: false,
        });
    }
    out
}

fn polish_plain_segment(
    text: &str,
    options: &Options,
    blocked: &[String],
    sentence_start: &mut bool,
) -> String {
    let mut out = String::with_capacity(text.len());
    let mut idx = 0usize;
    while idx < text.len() {
        let ch = text[idx..].chars().next().unwrap_or_default();
        if ch.is_alphabetic() || ch == '\'' {
            let start = idx;
            while idx < text.len() {
                let next = text[idx..].chars().next().unwrap_or_default();
                if next.is_alphanumeric() || next == '\'' {
                    idx += next.len_utf8();
                } else {
                    break;
                }
            }
            let word = &text[start..idx];
            let next_word = polish_word(word, options, blocked, *sentence_start);
            *sentence_start = false;
            out.push_str(&next_word);
        } else {
            out.push(ch);
            if matches!(ch, '.' | '!' | '?' | '\n') {
                *sentence_start = true;
            }
            idx += ch.len_utf8();
        }
    }
    out
}

fn polish_word(word: &str, options: &Options, blocked: &[String], sentence_start: bool) -> String {
    let lower = word.to_ascii_lowercase();
    if blocked.iter().any(|item| item == &lower) {
        return word.to_owned();
    }

    let mut value = word.to_owned();
    if options.fix_apostrophes
        && let Some(fixed) = apostrophe_replacement(&lower)
    {
        value = match_case(word, fixed);
    }
    if options.expand_contractions {
        let lower_after = value.to_ascii_lowercase();
        if let Some(expanded) = contraction_expansion(&lower_after) {
            value = match_case(&value, expanded);
        }
    }
    if options.fix_capitalization {
        if value == "i" {
            return "I".to_owned();
        }
        if let Some(rest) = value.strip_prefix("i'") {
            return format!("I'{rest}");
        }
        if sentence_start {
            let mut chars = value.chars();
            if let Some(first) = chars.next() {
                return format!("{}{}", first.to_uppercase(), chars.as_str());
            }
        }
    }
    value
}

fn append_terminal_period(text: &str) -> String {
    let trimmed = text.trim_end();
    if trimmed.is_empty() {
        return text.to_owned();
    }
    let last = trimmed.chars().last().unwrap_or_default();
    if matches!(
        last,
        '.' | '!' | '?' | ':' | ';' | ',' | ')' | ']' | '}' | '`' | '>'
    ) || trimmed.ends_with("```")
        || trimmed
            .rsplit_once(char::is_whitespace)
            .is_some_and(|(_, tail)| tail.starts_with("http://") || tail.starts_with("https://"))
        || trimmed.starts_with("http://")
        || trimmed.starts_with("https://")
    {
        return text.to_owned();
    }
    let trailing_ws = &text[trimmed.len()..];
    format!("{trimmed}.{trailing_ws}")
}

fn match_case(source: &str, replacement: &str) -> String {
    let mut chars = source.chars();
    let Some(first) = chars.next() else {
        return replacement.to_owned();
    };
    let all_caps = source.chars().filter(|c| c.is_alphabetic()).count() > 1
        && source
            .chars()
            .filter(|c| c.is_alphabetic())
            .all(char::is_uppercase);
    if all_caps {
        return replacement.to_ascii_uppercase();
    }
    if first.is_uppercase() {
        let mut rep = replacement.chars();
        if let Some(rfirst) = rep.next() {
            return format!("{}{}", rfirst.to_uppercase(), rep.as_str());
        }
    }
    replacement.to_owned()
}

fn apostrophe_replacement(lower: &str) -> Option<&'static str> {
    Some(match lower {
        "im" => "i'm",
        "ive" => "i've",
        "ill" => "i'll",
        "dont" => "don't",
        "doesnt" => "doesn't",
        "didnt" => "didn't",
        "cant" => "can't",
        "couldnt" => "couldn't",
        "wont" => "won't",
        "wouldnt" => "wouldn't",
        "shouldnt" => "shouldn't",
        "isnt" => "isn't",
        "arent" => "aren't",
        "wasnt" => "wasn't",
        "werent" => "weren't",
        "havent" => "haven't",
        "hasnt" => "hasn't",
        "hadnt" => "hadn't",
        "thats" => "that's",
        "whats" => "what's",
        "wheres" => "where's",
        "whos" => "who's",
        "heres" => "here's",
        "theres" => "there's",
        "youre" => "you're",
        "youve" => "you've",
        "youll" => "you'll",
        "youd" => "you'd",
        "theyre" => "they're",
        "theyve" => "they've",
        "theyll" => "they'll",
        "theyd" => "they'd",
        "weve" => "we've",
        "wed" => "we'd",
        "hes" => "he's",
        "shes" => "she's",
        "itll" => "it'll",
        "aint" => "ain't",
        "yall" => "y'all",
        _ => return None,
    })
}

fn contraction_expansion(lower: &str) -> Option<&'static str> {
    Some(match lower {
        "i'm" => "I am",
        "i've" => "I have",
        "i'll" => "I will",
        "i'd" => "I would",
        "don't" => "do not",
        "doesn't" => "does not",
        "didn't" => "did not",
        "can't" => "cannot",
        "couldn't" => "could not",
        "won't" => "will not",
        "wouldn't" => "would not",
        "shouldn't" => "should not",
        "isn't" => "is not",
        "aren't" => "are not",
        "wasn't" => "was not",
        "weren't" => "were not",
        "haven't" => "have not",
        "hasn't" => "has not",
        "hadn't" => "had not",
        "that's" => "that is",
        "what's" => "what is",
        "where's" => "where is",
        "who's" => "who is",
        "here's" => "here is",
        "there's" => "there is",
        "it's" => "it is",
        "you're" => "you are",
        "you've" => "you have",
        "you'll" => "you will",
        "you'd" => "you would",
        "they're" => "they are",
        "they've" => "they have",
        "they'll" => "they will",
        "they'd" => "they would",
        "we're" => "we are",
        "we've" => "we have",
        "we'll" => "we will",
        "we'd" => "we would",
        "he's" => "he is",
        "she's" => "she is",
        "it'll" => "it will",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn polishes_apostrophes_contractions_capitalization_and_punctuation() {
        let options = Options {
            quick_disable: false,
            blocked_words: "dont".to_owned(),
            fix_apostrophes: true,
            expand_contractions: true,
            fix_capitalization: true,
            fix_punctuation: true,
            fix_punctuation_frequency: 100,
        };
        assert_eq!(
            polish_message(
                "im sure dont worry it'll work `cant` https://example.com/cant ok",
                &options,
                0
            ),
            "I am sure dont worry it will work `cant` https://example.com/cant ok."
        );
        assert_eq!(
            polish_message("see https://example.com/cant", &options, 0),
            "See https://example.com/cant"
        );
    }

    #[test]
    fn quick_disable_backslash_skips_rewrites() {
        let options = Options {
            quick_disable: true,
            fix_capitalization: true,
            fix_punctuation: true,
            ..Options::default()
        };
        assert_eq!(polish_message("\\im raw", &options, 0), "im raw");
    }
}
