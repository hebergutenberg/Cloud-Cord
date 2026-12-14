//! The search box's tokens: the scanner of module 988665 with the rule table of module 224467 (`ea`), the value text
//! of `Rt` (module 822382) and the `FOCUS_SEARCH` prefill (module 586944 `ee`).
//!
//! The box holds plain text; the tokenizer only says which stretches are drawn as a filter (`searchFilter_tknKcK`) or
//! an answer (`searchAnswer_tknKcK`). A rule is tried at every offset, in table order; an answer rule only where the
//! filter it follows ended; an answer whose validator fails stays plain text.
use crate::editor::TokenSpan;

/// What a typed answer is checked against (`validator` of the answer rules).
pub(crate) trait Names {
    /// `ANSWER_USERNAME_*`: a username, or `@me`.
    fn user(&self, value: &str) -> bool;
    /// `ANSWER_IN`: the name of a channel or thread (disambiguated like `getTextChannelNameDisambiguations`).
    fn channel(&self, name: &str) -> bool;
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Filter {
    From,
    Mentions,
    Has,
    LinkFrom,
    FileType,
    FileName,
    Before,
    On,
    After,
    In,
    Pinned,
    AuthorType,
}

/// The rules in the order of `ea`'s object: each filter with the keys its regex accepts (`(on|during):`).
const FILTERS: [(Filter, &[&str]); 12] = [
    (Filter::From, &["from"]),
    (Filter::Mentions, &["mentions"]),
    (Filter::Has, &["has"]),
    (Filter::LinkFrom, &["linkFrom"]),
    (Filter::FileType, &["fileType"]),
    (Filter::FileName, &["fileName"]),
    (Filter::Before, &["before"]),
    (Filter::On, &["on", "during"]),
    (Filter::After, &["after"]),
    (Filter::In, &["in"]),
    (Filter::Pinned, &["pinned"]),
    (Filter::AuthorType, &["authorType"]),
];

/// `Y()` of module 224467: what `has:` accepts.
pub(crate) const HAS: [&str; 9] = [
    "image", "video", "link", "file", "embed", "sound", "poll", "sticker", "forward",
];
/// `K()`: what `authorType:` accepts.
const AUTHOR_TYPES: [&str; 3] = ["user", "bot", "webhook"];
/// `x()`: the words `before:`, `during:` and `after:` read as a day or a span.
const RELATIVE: [&str; 5] = ["today", "yesterday", "week", "month", "year"];
const MONTHS: [&str; 12] = [
    "january",
    "february",
    "march",
    "april",
    "may",
    "june",
    "july",
    "august",
    "september",
    "october",
    "november",
    "december",
];
const WEEKDAYS: [&str; 7] = [
    "sunday",
    "monday",
    "tuesday",
    "wednesday",
    "thursday",
    "friday",
    "saturday",
];

/// A filter key typed at the start of `rest` (`key:`, any case), with its length.
fn filter_at(rest: &str) -> Option<(Filter, usize)> {
    FILTERS.iter().find_map(|(filter, keys)| {
        keys.iter().find_map(|key| {
            let head = rest.get(..key.len())?;
            (head.eq_ignore_ascii_case(key) && rest[key.len()..].starts_with(':'))
                .then_some((*filter, key.len() + 1))
        })
    })
}

fn skip_space(text: &str) -> usize {
    text.len() - text.trim_start().len()
}

fn digits(text: &str) -> usize {
    text.bytes().take_while(u8::is_ascii_digit).count()
}

/// `D.Ut1`: `^\d{17,19}$`.
fn snowflake(text: &str) -> bool {
    (17..=19).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_digit())
}

/// `ei`: `\d{17,20}`, `@me`, `name#0000` or a username of 2 to 32 characters. The length matched and the value.
fn user_answer(text: &str) -> Option<usize> {
    let n = digits(text);
    if n >= 17 {
        return Some(n.min(20));
    }
    if text
        .get(..3)
        .is_some_and(|head| head.eq_ignore_ascii_case("@me"))
    {
        return Some(3);
    }
    let name: usize = text
        .chars()
        .take_while(|c| !matches!(c, '@' | '#' | ':'))
        .map(char::len_utf8)
        .sum();
    if name > 0 && text[name..].starts_with('#') && digits(&text[name + 1..]) >= 4 {
        return Some(name + 5);
    }
    let word = text
        .bytes()
        .take(32)
        .take_while(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.'))
        .count();
    (word >= 2).then_some(word)
}

/// `H`: a snowflake is taken as it is, `@me` is the signed-in account, a name must be a known username.
fn user_valid(value: &str, names: &dyn Names) -> bool {
    if snowflake(value) {
        return true;
    }
    if value.contains('#') {
        // A `name#0000` tag names a legacy account; accounts here have no discriminator.
        return false;
    }
    names.user(value)
}

/// `O`: `#?` then a quoted string (with `\\` and `\"` escapes) or a run of non-space characters.
/// The length matched and the value (without the hash).
fn channel_answer(text: &str) -> Option<(usize, &str)> {
    let hash = usize::from(text.starts_with('#'));
    let body = &text[hash..];
    if body.starts_with('"') {
        let bytes = body.as_bytes();
        let mut at = 1;
        while at < bytes.len() {
            match bytes[at] {
                b'\\' if matches!(bytes.get(at + 1), Some(b'\\' | b'"')) => at += 2,
                b'\\' | b'"' => break,
                _ => at += 1,
            }
        }
        if bytes.get(at) == Some(&b'"') {
            return Some((hash + at + 1, &body[..=at]));
        }
    }
    let run = body.find(char::is_whitespace).unwrap_or(body.len());
    if run > 0 {
        return Some((hash + run, &body[..run]));
    }
    // `#?` gives the hash back when nothing follows it.
    (hash == 1).then_some((1, "#"))
}

/// `W`: a snowflake, or the exact name of a channel or thread of the search.
fn channel_valid(value: &str, names: &dyn Names) -> bool {
    if snowflake(value) {
        return true;
    }
    let name = if value.len() >= 2 && value.starts_with('"') && value.ends_with('"') {
        unescape(&value[1..value.len() - 1])
    } else {
        value.to_owned()
    };
    names.channel(&name)
}

/// `replaceAll(/\\(.)/g, ...)`: a backslash and the character after it become that character.
fn unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match (c, chars.clone().next()) {
            ('\\', Some(next)) => {
                out.push(next);
                chars.next();
            }
            _ => out.push(c),
        }
    }
    out
}

/// `L`: one of `list` (any case, longest first) after an optional `-`. The exact-case word is what validates.
fn word_answer<'a>(text: &'a str, list: &[&str]) -> Option<(usize, &'a str)> {
    let minus = usize::from(text.starts_with('-'));
    let mut sorted: Vec<&&str> = list.iter().collect();
    sorted.sort_by_key(|word| std::cmp::Reverse(word.len()));
    let rest = &text[minus..];
    sorted.into_iter().find_map(|word| {
        let head = rest.get(..word.len())?;
        head.eq_ignore_ascii_case(word)
            .then_some((minus + word.len(), head))
    })
}

fn word_valid(head: &str, list: &[&str]) -> bool {
    list.contains(&head)
}

/// `F`: `true` or `false`.
fn pinned_answer(text: &str) -> Option<(usize, &str)> {
    ["true", "false"].iter().find_map(|word| {
        let head = text.get(..word.len())?;
        head.eq_ignore_ascii_case(word)
            .then_some((word.len(), head))
    })
}

/// `k`: `YYYY-M-D`, `YYYY-M`, `YYYY` or a word without digits.
fn date_answer(text: &str) -> Option<usize> {
    if digits(text) >= 4 {
        let rest = &text[4..];
        if let Some(after) = rest.strip_prefix('-') {
            let month = digits(after).min(2);
            if month > 0 {
                let tail = &after[month..];
                if let Some(day_text) = tail.strip_prefix('-') {
                    let day = digits(day_text).min(2);
                    if day > 0 {
                        return Some(4 + 1 + month + 1 + day);
                    }
                }
                return Some(4 + 1 + month);
            }
        }
        return Some(4);
    }
    let word: usize = text
        .chars()
        .take_while(|c| !c.is_ascii_digit() && !c.is_whitespace())
        .map(char::len_utf8)
        .sum();
    (word > 0).then_some(word)
}

/// `j`: a relative word, a month, a weekday, a year or a date moment reads.
fn date_valid(answer: &str) -> bool {
    let lower = answer.trim().to_lowercase();
    if RELATIVE.contains(&lower.as_str())
        || MONTHS.contains(&lower.as_str())
        || WEEKDAYS.contains(&lower.as_str())
    {
        return true;
    }
    let mut parts = lower.split('-');
    let (Some(year), month, day) = (parts.next(), parts.next(), parts.next()) else {
        return false;
    };
    if year.len() != 4 || !year.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    let Ok(year) = year.parse::<i32>() else {
        return false;
    };
    let month = match month {
        None => return true,
        Some(month) => match month.parse::<u32>() {
            Ok(month) if (1..=12).contains(&month) => month,
            _ => return false,
        },
    };
    match day {
        None => true,
        Some(day) => day
            .parse::<u32>()
            .is_ok_and(|day| chrono::NaiveDate::from_ymd_opt(year, month, day).is_some()),
    }
}

/// `R`: a run of non-space characters.
fn word_run(text: &str) -> Option<usize> {
    let run = text.find(char::is_whitespace).unwrap_or(text.len());
    (run > 0).then_some(run)
}

/// The answer a filter takes at the start of `rest`, leading space included (every answer rule starts with `\s*`).
fn answer_len(filter: Filter, rest: &str, names: &dyn Names) -> Option<usize> {
    let space = skip_space(rest);
    let text = &rest[space..];
    let len = match filter {
        Filter::From | Filter::Mentions => {
            let len = user_answer(text)?;
            user_valid(&text[..len], names).then_some(len)?
        }
        Filter::In => {
            let (len, value) = channel_answer(text)?;
            channel_valid(value, names).then_some(len)?
        }
        Filter::Has => {
            let (len, head) = word_answer(text, &HAS)?;
            word_valid(head.trim_start_matches('-'), &HAS).then_some(len)?
        }
        Filter::AuthorType => {
            let (len, head) = word_answer(text, &AUTHOR_TYPES)?;
            word_valid(head.trim_start_matches('-'), &AUTHOR_TYPES).then_some(len)?
        }
        Filter::Pinned => {
            let (len, head) = pinned_answer(text)?;
            matches!(head, "true" | "false").then_some(len)?
        }
        Filter::Before | Filter::On | Filter::After => {
            let len = date_answer(text)?;
            date_valid(&text[..len]).then_some(len)?
        }
        Filter::LinkFrom | Filter::FileType | Filter::FileName => word_run(text)?,
    };
    Some(space + len)
}

/// Answers the pinned client deletes whole on Backspace and Delete: the rules without `mutable`.
fn answer_mutable(filter: Filter) -> bool {
    !matches!(filter, Filter::Has | Filter::Pinned | Filter::AuthorType)
}

/// The filter and answer stretches of `text`, in order.
pub(crate) fn tokenize(text: &str, names: &dyn Names) -> Vec<TokenSpan> {
    let mut out = Vec::new();
    let mut at = 0;
    // The last token: the filter it was (answers follow only a filter that ends exactly here) and where it ended.
    let mut last: Option<(Option<Filter>, usize)> = None;
    while at < text.len() {
        let rest = &text[at..];
        let answer = last
            .and_then(|(filter, end)| filter.filter(|_| end == at))
            .and_then(|filter| answer_len(filter, rest, names).map(|len| (filter, len)));
        if let Some((filter, len)) = answer {
            out.push(TokenSpan {
                range: at..at + len,
                filter: false,
                mutable: answer_mutable(filter),
            });
            at += len;
            last = Some((None, at));
        } else if let Some((filter, len)) = filter_at(rest) {
            out.push(TokenSpan {
                range: at..at + len,
                filter: true,
                mutable: false,
            });
            at += len;
            last = Some((Some(filter), at));
        } else {
            at += rest.chars().next().map_or(1, char::len_utf8);
        }
    }
    out
}

/// The tokens of a text no one has checked against the known names yet: every answer that has the shape of one.
pub(crate) fn lenient(text: &str) -> Vec<TokenSpan> {
    struct Anything;
    impl Names for Anything {
        fn user(&self, _: &str) -> bool {
            true
        }
        fn channel(&self, _: &str) -> bool {
            true
        }
    }
    tokenize(text, &Anything)
}

/// `N`: a name holding a space, a quote or a backslash goes in quotes with the quote and the backslash escaped.
pub(crate) fn quote(name: &str) -> String {
    if !name.contains([' ', '\\', '"']) {
        return name.to_owned();
    }
    let mut out = String::from("\"");
    for c in name.chars() {
        if matches!(c, '\\' | '"') {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('"');
    out
}

/// What `Rt` names the current channel as.
pub(crate) enum Scope<'a> {
    /// A server channel (a forum or a voice channel too): `#name`.
    Channel(&'a str),
    /// A thread or a forum post: the name alone.
    Thread(&'a str),
    /// A direct message: the other person's username.
    Dm(&'a str),
    /// A group: its name, or the members' names.
    Group(&'a str),
}

/// The text Ctrl+F puts in the box: `in:` straight against the value, and a space after it (`J` adds one when the
/// query lacks it). The caller replaces the whole box with it.
pub(crate) fn prefill(scope: Scope) -> String {
    let (hash, name) = match scope {
        Scope::Channel(name) => ("#", name),
        Scope::Thread(name) | Scope::Dm(name) | Scope::Group(name) => ("", name),
    };
    format!("in:{hash}{} ", quote(name))
}

/// The query a thread, a forum post or a group name in quotes needs read as one value: joins the words of
/// `in:"..."` back into one.
pub(crate) fn quoted_end(text: &str) -> Option<usize> {
    let body = text.strip_prefix('#').unwrap_or(text);
    let hash = text.len() - body.len();
    if !body.starts_with('"') {
        return None;
    }
    let bytes = body.as_bytes();
    let mut at = 1;
    while at < bytes.len() {
        match bytes[at] {
            b'\\' if matches!(bytes.get(at + 1), Some(b'\\' | b'"')) => at += 2,
            b'\\' | b'"' => break,
            _ => at += 1,
        }
    }
    (bytes.get(at) == Some(&b'"')).then_some(hash + at + 1)
}

/// The text of a quoted value without its quotes and escapes; other text as it is.
pub(crate) fn unquote(value: &str) -> String {
    let value = value.strip_prefix('#').unwrap_or(value);
    if value.len() >= 2 && value.starts_with('"') && value.ends_with('"') {
        unescape(&value[1..value.len() - 1])
    } else {
        value.to_owned()
    }
}

/// `getTextChannelNameDisambiguations`: of channels in order, the second of a name is `name~1`, the third `name~2`.
pub(crate) fn disambiguate<'a>(names: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let mut seen: std::collections::HashMap<&str, u32> = std::collections::HashMap::new();
    names
        .into_iter()
        .map(|name| match seen.get(name).copied() {
            None => {
                seen.insert(name, 1);
                name.to_owned()
            }
            Some(count) => {
                seen.insert(name, count + 1);
                format!("{name}~{count}")
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Known;
    impl Names for Known {
        fn user(&self, value: &str) -> bool {
            matches!(value, "lorean" | "@me")
        }
        fn channel(&self, name: &str) -> bool {
            matches!(name, "general" | "my thread" | "a \"b\"")
        }
    }

    fn spans(text: &str) -> Vec<(&str, bool)> {
        tokenize(text, &Known)
            .into_iter()
            .map(|span| (&text[span.range], span.filter))
            .collect()
    }

    #[test]
    fn a_filter_and_its_answer_are_two_tokens_and_the_free_text_stays_plain() {
        assert_eq!(
            spans("in:#general hello"),
            vec![("in:", true), ("#general", false)]
        );
        // The answer holds its leading space.
        assert_eq!(
            spans("from: lorean hello"),
            vec![("from:", true), (" lorean", false)]
        );
    }

    #[test]
    fn an_answer_that_names_nothing_leaves_the_filter_alone() {
        assert_eq!(spans("in:#nope hello"), vec![("in:", true)]);
        assert_eq!(spans("from:ghost"), vec![("from:", true)]);
        assert_eq!(spans("has:nothing"), vec![("has:", true)]);
    }

    #[test]
    fn rules_apply_at_every_offset_and_in_any_case() {
        assert_eq!(spans("within:x"), vec![("in:", true)]);
        assert_eq!(spans("IN:general"), vec![("IN:", true), ("general", false)]);
        assert_eq!(
            spans("on:today during:2024-02-29"),
            vec![
                ("on:", true),
                ("today", false),
                ("during:", true),
                ("2024-02-29", false),
            ]
        );
    }

    #[test]
    fn has_pinned_and_author_type_validate_with_exact_words() {
        assert_eq!(spans("has:image"), vec![("has:", true), ("image", false)]);
        assert_eq!(spans("has:-link"), vec![("has:", true), ("-link", false)]);
        assert_eq!(spans("has:IMAGE"), vec![("has:", true)]);
        assert_eq!(
            spans("pinned:true authorType:bot"),
            vec![
                ("pinned:", true),
                ("true", false),
                ("authorType:", true),
                ("bot", false)
            ]
        );
    }

    #[test]
    fn dates_follow_the_calendar() {
        assert_eq!(
            spans("before:2024-02-30"),
            vec![("before:", true)],
            "30 February is no day"
        );
        assert_eq!(
            spans("after:2024-01"),
            vec![("after:", true), ("2024-01", false)]
        );
        assert_eq!(
            spans("before:friday"),
            vec![("before:", true), ("friday", false)]
        );
    }

    #[test]
    fn quoted_channel_names_are_one_answer() {
        assert_eq!(
            spans("in:\"my thread\" x"),
            vec![("in:", true), ("\"my thread\"", false)]
        );
        assert_eq!(
            spans("in:#\"a \\\"b\\\"\""),
            vec![("in:", true), ("#\"a \\\"b\\\"\"", false)]
        );
    }

    #[test]
    fn only_the_answers_without_mutable_go_whole() {
        let text = "in:#general has:image";
        let tokens = tokenize(text, &Known);
        let flags: Vec<(bool, bool)> = tokens.iter().map(|t| (t.filter, t.mutable)).collect();
        assert_eq!(
            flags,
            vec![(true, false), (false, true), (true, false), (false, false)]
        );
    }

    #[test]
    fn names_with_spaces_or_quotes_are_quoted_and_escaped() {
        assert_eq!(quote("general"), "general");
        assert_eq!(quote("my thread"), "\"my thread\"");
        assert_eq!(quote("a \"b\" \\"), "\"a \\\"b\\\" \\\\\"");
        assert_eq!(unquote(&quote("a \"b\" \\")), "a \"b\" \\");
    }

    #[test]
    fn ctrl_f_names_the_current_place_as_the_official_client_does() {
        assert_eq!(prefill(Scope::Channel("general")), "in:#general ");
        assert_eq!(prefill(Scope::Thread("my thread")), "in:\"my thread\" ");
        assert_eq!(prefill(Scope::Dm("lorean")), "in:lorean ");
        assert_eq!(prefill(Scope::Group("a, b")), "in:\"a, b\" ");
        assert_eq!(prefill(Scope::Channel("my forum")), "in:#\"my forum\" ");
    }

    #[test]
    fn the_prefilled_text_is_a_filter_and_a_known_answer() {
        assert_eq!(
            spans(&prefill(Scope::Channel("general"))),
            vec![("in:", true), ("#general", false)]
        );
        assert_eq!(
            spans(&prefill(Scope::Thread("my thread"))),
            vec![("in:", true), ("\"my thread\"", false)]
        );
    }

    #[test]
    fn same_named_channels_get_a_counter() {
        assert_eq!(
            disambiguate(["general", "chat", "general", "general"]),
            vec!["general", "chat", "general~1", "general~2"]
        );
    }

    #[test]
    fn a_quoted_value_ends_at_its_closing_quote() {
        assert_eq!(quoted_end("\"my thread\" hello"), Some(11));
        assert_eq!(quoted_end("#\"a \\\" b\" x"), Some(9));
        assert_eq!(quoted_end("\"open"), None);
        assert_eq!(quoted_end("plain"), None);
    }
}
