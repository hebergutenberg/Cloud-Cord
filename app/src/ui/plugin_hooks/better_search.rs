//! BetterSearch (Vencord `src/plugins/betterSearch`, GPL-3.0-or-later): message search takes the filters the search API
//! knows but the search bar does not offer. Not part of the pinned client.
//!
//! Each filter is `key:` then an answer: `includeNsfw:` and `mentionEveryone:` (`true` or `false`),
//! `repliedToMessageId:`, `repliedToUserId:`, `mentionsRoleId:` and `commandId:` (an id of 17 to 20 digits),
//! `embedType:` (`image`, `video`, `gif`, `sound`, `article` offered), `embedProvider:` and `commandName:` (a word) and
//! `slop:` (0 to 100). The key is matched without regard to case; the answer goes to the query parameter of the same
//! name in snake case (`include_nsfw=true`), a boolean read as `true` only when written exactly so. The filters also
//! join the search bar's Filters list.

/// The kind of answer a filter takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Answer {
    Bool,
    Id,
    Word,
    Slop,
}

/// The filters: key, query key, answer kind.
pub(super) const FILTERS: [(&str, &str, Answer); 10] = [
    ("includeNsfw", "include_nsfw", Answer::Bool),
    ("repliedToMessageId", "replied_to_message_id", Answer::Id),
    ("repliedToUserId", "replied_to_user_id", Answer::Id),
    ("mentionsRoleId", "mentions_role_id", Answer::Id),
    ("mentionEveryone", "mention_everyone", Answer::Bool),
    ("embedType", "embed_type", Answer::Word),
    ("embedProvider", "embed_provider", Answer::Word),
    ("commandId", "command_id", Answer::Id),
    ("commandName", "command_name", Answer::Word),
    ("slop", "slop", Answer::Slop),
];

/// The answer's regular expression (`BOOL_REGEX`, `ID_REGEX`, `WORD_REGEX`, `SLOP_REGEX`) and `parse`: the value sent,
/// or `None` when the answer does not match.
pub(super) fn parse(answer: Answer, value: &str) -> Option<String> {
    let value = value.trim();
    match answer {
        // `/^\s*(true|false)/i`, then `getFullMatch().trim() === "true"`.
        Answer::Bool => {
            let lower = value.to_lowercase();
            (lower.starts_with("true") || lower.starts_with("false"))
                .then(|| (value == "true").to_string())
        }
        // `/^\s*\d{17,20}\b/`.
        Answer::Id => {
            let digits = value.chars().take_while(char::is_ascii_digit).count();
            let bounded = value[digits..]
                .chars()
                .next()
                .is_none_or(|next| !(next.is_alphanumeric() || next == '_'));
            ((17..=20).contains(&digits) && bounded).then(|| value[..digits].to_owned())
        }
        Answer::Word => (!value.is_empty()).then(|| value.to_owned()),
        // `/^\s*(?:[0-9]|[1-9][0-9]|100)\b/`, then `Number(...)`.
        Answer::Slop => {
            let number: u32 = value.parse().ok()?;
            (number <= 100 && (value == "0" || !value.starts_with('0'))).then(|| number.to_string())
        }
    }
}

/// A search word `key:value`: the query key and the value, when `key` is one of the filters.
pub(super) fn filter_in(key: &str, value: &str) -> Option<(&'static str, String)> {
    let (_, query_key, answer) = FILTERS
        .iter()
        .find(|(name, _, _)| name.eq_ignore_ascii_case(key))?;
    Some((query_key, parse(*answer, value)?))
}

/// The search bar's word, while the plugin is on.
pub(in crate::ui) fn better_search_filter(
    key: &str,
    value: &str,
) -> Option<(&'static str, String)> {
    if crate::plugins::bypassed() || !crate::plugin_on!("BetterSearch") {
        return None;
    }
    filter_in(key, value)
}

/// Whether a query key is one of the plugin's (sent as written).
pub(in crate::ui) fn better_search_key(name: &str) -> bool {
    FILTERS.iter().any(|(_, query_key, _)| *query_key == name)
}

/// The keys the Filters list adds, while the plugin is on.
pub(in crate::ui) fn better_search_keys() -> Vec<&'static str> {
    if crate::plugins::bypassed() || !crate::plugin_on!("BetterSearch") {
        return Vec::new();
    }
    FILTERS.iter().map(|(name, _, _)| *name).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_read_their_answers_and_name_their_query_keys() {
        assert_eq!(
            filter_in("includeNsfw", "true"),
            Some(("include_nsfw", "true".to_owned()))
        );
        // The answer matches without case; the value is true only when written so.
        assert_eq!(
            filter_in("INCLUDENSFW", "True"),
            Some(("include_nsfw", "false".to_owned()))
        );
        assert_eq!(filter_in("mentionEveryone", "yes"), None);
        assert_eq!(
            filter_in("repliedToUserId", "903573240566399026"),
            Some(("replied_to_user_id", "903573240566399026".to_owned()))
        );
        assert_eq!(filter_in("repliedToUserId", "1234"), None);
        assert_eq!(filter_in("commandId", "903573240566399026x"), None);
        assert_eq!(
            filter_in("embedType", "gif"),
            Some(("embed_type", "gif".to_owned()))
        );
        assert_eq!(filter_in("slop", "100"), Some(("slop", "100".to_owned())));
        assert_eq!(filter_in("slop", "101"), None);
        assert_eq!(filter_in("slop", "07"), None);
        assert_eq!(filter_in("from", "x"), None);
        assert!(better_search_key("mentions_role_id"));
        assert!(better_search_filter("slop", "5").is_none(), "off");
        assert!(better_search_keys().is_empty());
    }
}
