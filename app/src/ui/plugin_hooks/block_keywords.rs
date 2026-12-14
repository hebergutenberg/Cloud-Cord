//! BlockKeywords (Equicord `src/equicordplugins/blockKeywords`, GPL-3.0-or-later): a message whose text, or an embed's
//! title or description, matches one of your keywords is treated as if its author were blocked: it folds into
//! "N blocked messages". Not part of the pinned client.
//!
//! `blockedWords` is split at commas (not those inside `[...]` or `{n,m}`); each piece is a regular expression with
//! `useRegex`, else a whole word (`\b...\b`, escaped); `caseSensitive` off adds `i`. With `ignoreBlockedMessages` a
//! new matching message is dropped before the MessageStore and ReadStateStore take it, so it neither shows nor counts
//! as unread. JavaScript's `\b` is ASCII-only; here a word boundary also counts Unicode letters, and a pattern the
//! regex engine here refuses (look-around, back-references) matches nothing.
//!
//! GAP: the Regex Helper section of the card (a test box listing which pattern matches).

use super::super::Root;
use crate::plugins::State;
use dc_state::Message;
use regex::{Regex, RegexBuilder};
use serde_json::Value;
use std::cell::RefCell;

const ID: &str = "BlockKeywords";

/// `splitPatterns`.
pub(super) fn split_patterns(input: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut piece = String::new();
    let (mut square, mut brace) = (false, false);
    let chars: Vec<char> = input.chars().collect();
    let mut index = 0;
    while index < chars.len() {
        let ch = chars[index];
        match ch {
            '[' if !square => square = chars[index + 1..].contains(&']'),
            ']' if square => square = false,
            // `\{(\d+,?\d*|,\d+)\}`: a quantifier's comma.
            '{' if !square => brace = quantifier_at(&chars[index..]),
            '}' if brace => brace = false,
            ',' if !square && !brace => {
                let trimmed = piece.trim();
                if !trimmed.is_empty() {
                    out.push(trimmed.to_owned());
                }
                piece.clear();
                index += 1;
                continue;
            }
            _ => {}
        }
        piece.push(ch);
        index += 1;
    }
    let trimmed = piece.trim();
    if !trimmed.is_empty() {
        out.push(trimmed.to_owned());
    }
    out
}

/// `{` starts `{n,m}`, `{n,}` or `{,m}`.
fn quantifier_at(chars: &[char]) -> bool {
    let Some(end) = chars.iter().position(|ch| *ch == '}') else {
        return false;
    };
    let inner: String = chars[1..end].iter().collect();
    let Some((left, right)) = inner.split_once(',') else {
        return false;
    };
    let digits = |text: &str| text.chars().all(|ch| ch.is_ascii_digit());
    (!left.is_empty() && digits(left) && digits(right))
        || (left.is_empty() && !right.is_empty() && digits(right))
}

/// The keywords as the plugin compiles them in `start`.
pub(super) fn compile(words: &str, use_regex: bool, case_sensitive: bool) -> Vec<Regex> {
    split_patterns(words)
        .into_iter()
        .filter_map(|word| {
            let pattern = if use_regex {
                word
            } else {
                format!(r"\b{}\b", regex::escape(&word))
            };
            RegexBuilder::new(&pattern)
                .case_insensitive(!case_sensitive)
                .build()
                .ok()
        })
        .collect()
}

/// `containsBlockedKeywords`: the content, or an embed's title or description, matches.
pub(super) fn matches(
    keywords: &[Regex],
    content: &str,
    embeds: &[(Option<&str>, Option<&str>)],
) -> bool {
    let test = |text: &str| keywords.iter().any(|regex| regex.is_match(text));
    test(content)
        || embeds
            .iter()
            .any(|(title, description)| title.is_some_and(test) || description.is_some_and(test))
}

#[derive(Clone)]
pub(super) struct Settings {
    keywords: Vec<Regex>,
    ignore_new: bool,
}

thread_local! {
    /// The compiled keywords and the plugin revision they were built at.
    static CACHE: RefCell<Option<(u64, Option<Settings>)>> = const { RefCell::new(None) };
}

pub(super) fn read(state: &State) -> Option<Settings> {
    if !state.is_on(ID) {
        return None;
    }
    let flag = |key| state.value(ID, key) == Value::Bool(true);
    let words = state
        .value(ID, "blockedWords")
        .as_str()
        .unwrap_or_default()
        .to_owned();
    // `predicate: () => settings.store.blockedWords !== ""`.
    if words.is_empty() {
        return None;
    }
    let keywords = compile(&words, flag("useRegex"), flag("caseSensitive"));
    if keywords.is_empty() {
        return None;
    }
    Some(Settings {
        keywords,
        ignore_new: flag("ignoreBlockedMessages"),
    })
}

fn current() -> Option<Settings> {
    if crate::plugins::bypassed() {
        return None;
    }
    let revision = crate::plugins::revision();
    CACHE.with(|cache| {
        if let Some((at, settings)) = cache.borrow().as_ref()
            && *at == revision
        {
            return settings.clone();
        }
        let settings = crate::plugins::with(read);
        *cache.borrow_mut() = Some((revision, settings.clone()));
        settings
    })
}

fn message_matches(settings: &Settings, message: &Message) -> bool {
    let embeds: Vec<(Option<&str>, Option<&str>)> = message
        .embeds
        .iter()
        .map(|embed| (embed.title.as_deref(), embed.description.as_deref()))
        .collect();
    matches(&settings.keywords, &message.content, &embeds)
}

/// NoBlockedMessages' `blockedContent`: BlockKeywords is on with `ignoreBlockedMessages` and the message matches.
pub(super) fn suppresses(message: &Message) -> bool {
    current().is_some_and(|settings| settings.ignore_new && message_matches(&settings, message))
}

/// `message.blocked || containsBlockedKeywords(message)` for the message list.
pub(in crate::ui) fn block_keywords_blocks(message: &Message) -> bool {
    current().is_some_and(|settings| message_matches(&settings, message))
}

impl Root {
    /// `ignoreBlockedMessages`: a new matching message is dropped before the stores take it.
    pub(in crate::ui) fn block_keywords_drops(&self, name: &str, data: &Value) -> bool {
        if name != "MESSAGE_CREATE" {
            return false;
        }
        let Some(settings) = current().filter(|settings| settings.ignore_new) else {
            return false;
        };
        Message::from_value(data).is_some_and(|message| message_matches(&settings, &message))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn patterns_split_at_commas_outside_classes_and_quantifiers() {
        assert_eq!(split_patterns("a, b ,,c"), ["a", "b", "c"]);
        assert_eq!(
            split_patterns("[a,b]x, y{1,3}, z"),
            ["[a,b]x", "y{1,3}", "z"]
        );
        assert_eq!(split_patterns("q{,2}, w{x,y}"), ["q{,2}", "w{x", "y}"]);
    }

    #[test]
    fn words_match_whole_and_regexes_as_written() {
        let words = compile("spoiler, c++", false, false);
        assert!(matches(&words, "no SPOILER here", &[]));
        assert!(!matches(&words, "spoilers", &[]));
        assert!(matches(&words, "x", &[(Some("about spoiler"), None)]));
        let exact = compile("Spoiler", false, true);
        assert!(!matches(&exact, "spoiler", &[]));
        let regex = compile("^gm+$", true, false);
        assert!(matches(&regex, "GMMM", &[]));
        assert!(!matches(&regex, "gm everyone", &[]));
        assert!(compile("(?<=x)y", true, false).is_empty());
        let mut state = State::default();
        state.set_enabled(ID, true);
        assert!(read(&state).is_none(), "no words, no plugin");
        state.set_value(ID, "blockedWords", &json!("spoiler"));
        let settings = read(&state).unwrap();
        assert!(settings.ignore_new);
    }
}
