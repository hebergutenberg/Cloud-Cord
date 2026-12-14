//! TextReplace (Vencord `src/plugins/textReplace`, GPL-3.0-or-later): replaces text in outgoing and incoming
//! messages using plain string rules and regular expressions. Expressions run on Rust's `regex` crate (linear time,
//! no look-around or backreferences); a pattern the engine refuses reports an error in the rule editor and is
//! skipped when applying rules.

use crate::plugins::outgoing_text::replace_text;
use regex::{Regex, RegexBuilder};
use serde_json::{Value, json};

/// `TEXT_REPLACE_RULES_EXEMPT_CHANNEL_IDS` + `SUPPORT_CHANNEL_IDS`: channels where outgoing replacement is skipped
/// so sharing rules does not rewrite them.
pub(crate) const EXEMPT_CHANNEL_IDS: &[u64] = &[
    1_102_784_112_584_040_479, // Vencord #textreplace-rules
    1_419_347_113_745_059_961, // Equicord Requests
    1_297_590_739_911_573_585, // Equicord Support
    1_026_515_880_080_842_772, // Vencord Support
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Scope {
    Mine,
    Others,
    All,
}

impl Scope {
    pub(crate) fn parse(value: Option<&str>) -> Self {
        match value {
            Some("othersMessages") => Scope::Others,
            Some("allMessages") => Scope::All,
            _ => Scope::Mine,
        }
    }

    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Scope::Mine => "myMessages",
            Scope::Others => "othersMessages",
            Scope::All => "allMessages",
        }
    }

    fn applies_to(self, target: Scope) -> bool {
        target == Scope::All || self == Scope::All || self == target
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Rule {
    pub name: String,
    pub find: String,
    pub replace: String,
    pub only_if_includes: String,
    pub scope: Scope,
}

impl Rule {
    pub(crate) fn from_value(value: &Value) -> Option<Self> {
        let obj = value.as_object()?;
        Some(Self {
            name: obj
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            find: obj
                .get("find")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            replace: obj
                .get("replace")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            only_if_includes: obj
                .get("onlyIfIncludes")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            scope: Scope::parse(obj.get("scope").and_then(Value::as_str)),
        })
    }

    pub(crate) fn to_value(&self) -> Value {
        json!({
            "name": self.name,
            "find": self.find,
            "replace": self.replace,
            "onlyIfIncludes": self.only_if_includes,
            "scope": self.scope.as_str(),
        })
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.find.is_empty()
    }
}

pub(crate) fn rules_from_value(value: &Value) -> Vec<Rule> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Rule::from_value)
        .collect()
}

pub(crate) fn is_exempt_channel(channel: Option<u64>) -> bool {
    channel.is_some_and(|id| EXEMPT_CHANNEL_IDS.contains(&id))
}

/// Parses `str.match(/^(\/)?(.+?)(?:\/([gimsuyv]*))?$/)`: `/pattern/flags`, `pattern/flags` or plain `pattern`
/// (which defaults to `"g"`, whereas `/pattern/` has explicit empty flags `""`).
pub(crate) fn split_regex(input: &str) -> (&str, &str) {
    let body = match input.strip_prefix('/') {
        Some(rest) if !rest.is_empty() => rest,
        _ => input,
    };
    if let Some(pos) = body.rfind('/')
        && pos > 0
    {
        let flags = &body[pos + 1..];
        if flags.chars().all(|ch| "gimsuyv".contains(ch)) {
            return (&body[..pos], flags);
        }
    }
    (body, "g")
}

/// A compiled `TextReplace` regular expression.
pub(crate) struct CompiledRegex {
    pub regex: Regex,
    pub global: bool,
    pub sticky: bool,
}

/// Compiles `stringToRegex(spec)`, returning the engine error message if invalid or unsupported.
pub(crate) fn compile_regex(spec: &str) -> Result<CompiledRegex, String> {
    let (pattern, flags) = split_regex(spec);
    let mut seen = String::new();
    for ch in flags.chars() {
        if !seen.contains(ch) {
            seen.push(ch);
        }
    }
    if seen.contains('u') && seen.contains('v') {
        return Err("Invalid flags: cannot use both 'u' and 'v'".to_owned());
    }
    let regex = RegexBuilder::new(pattern)
        .case_insensitive(seen.contains('i'))
        .multi_line(seen.contains('m'))
        .dot_matches_new_line(seen.contains('s'))
        .crlf(true)
        .build()
        .map_err(|err| err.to_string())?;
    Ok(CompiledRegex {
        regex,
        global: seen.contains('g'),
        sticky: seen.contains('y'),
    })
}

/// Strips at most one leading whitespace char and one trailing whitespace char (`/^\s|\s$/g`).
fn strip_edge_whitespace(text: &str) -> String {
    let mut chars = text.char_indices();
    let start = match chars.next() {
        Some((_, ch)) if ch.is_whitespace() => ch.len_utf8(),
        _ => 0,
    };
    let rest = &text[start..];
    let end = match rest.char_indices().next_back() {
        Some((at, ch)) if ch.is_whitespace() => at,
        _ => rest.len(),
    };
    rest[..end].to_owned()
}

/// Applies string rules then regex rules to `content` for `scope`, matching `applyRules`.
pub(crate) fn apply_rules(
    content: &str,
    scope: Scope,
    string_rules: &[Rule],
    regex_rules: &[Rule],
) -> String {
    if content.is_empty() {
        return String::new();
    }
    let mut content = content.to_owned();
    for rule in string_rules {
        if rule.find.is_empty()
            || (!rule.only_if_includes.is_empty() && !content.contains(&rule.only_if_includes))
            || !rule.scope.applies_to(scope)
        {
            continue;
        }
        let replacement = rule.replace.replace("\\n", "\n");
        let padded = format!(" {content} ");
        let replaced = replace_text(&padded, &rule.find, &replacement, true);
        content = strip_edge_whitespace(&replaced);
    }
    for rule in regex_rules {
        if rule.find.is_empty()
            || (!rule.only_if_includes.is_empty() && !content.contains(&rule.only_if_includes))
            || !rule.scope.applies_to(scope)
        {
            continue;
        }
        if let Ok(compiled) = compile_regex(&rule.find) {
            let replacement = rule.replace.replace("\\n", "\n");
            content = crate::plugins::outgoing_text::replace_regex(
                &content,
                &compiled.regex,
                &replacement,
                compiled.global,
                compiled.sticky,
            );
        }
    }
    content.trim().to_owned()
}

/// Serializes `stringRules` and `regexRules` as a TextReplace JSON file (`exportRules`).
pub(crate) fn export_rules_json(string_rules: &Value, regex_rules: &Value) -> Vec<u8> {
    let payload = json!({
        "stringRules": rules_from_value(string_rules).into_iter().map(|rule| rule.to_value()).collect::<Vec<_>>(),
        "regexRules": rules_from_value(regex_rules).into_iter().map(|rule| rule.to_value()).collect::<Vec<_>>(),
    });
    serde_json::to_vec_pretty(&payload).unwrap_or_default()
}

/// Imports `stringRules` and `regexRules` from a TextReplace JSON file, appending non-empty imported rules after
/// existing non-empty ones (`importRules`).
pub(crate) fn import_rules_json(
    bytes: &[u8],
    existing_string: &Value,
    existing_regex: &Value,
) -> Result<(Value, Value), String> {
    let data: Value = serde_json::from_slice(bytes)
        .map_err(|_| "Could not import rules. Choose a valid TextReplace JSON file.".to_owned())?;
    let Some(obj) = data.as_object() else {
        return Err("Could not import rules. Choose a valid TextReplace JSON file.".to_owned());
    };
    if !obj.contains_key("stringRules") && !obj.contains_key("regexRules") {
        return Err("Could not import rules. Choose a valid TextReplace JSON file.".to_owned());
    }
    let merge = |existing: &Value, key: &str| -> Value {
        let mut out: Vec<Value> = rules_from_value(existing)
            .into_iter()
            .filter(|rule| !rule.is_empty())
            .map(|rule| rule.to_value())
            .collect();
        if let Some(arr) = obj.get(key).and_then(Value::as_array) {
            for item in arr {
                if let Some(rule) = Rule::from_value(item)
                    && !rule.is_empty()
                {
                    out.push(rule.to_value());
                }
            }
        }
        Value::Array(out)
    };
    Ok((
        merge(existing_string, "stringRules"),
        merge(existing_regex, "regexRules"),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn str_rule(find: &str, replace: &str) -> Rule {
        Rule {
            name: String::new(),
            find: find.to_owned(),
            replace: replace.to_owned(),
            only_if_includes: String::new(),
            scope: Scope::Mine,
        }
    }

    #[test]
    fn string_rules_pad_edges_and_respect_scope_and_only_if_includes() {
        let string_rules = vec![
            str_rule(" brb ", " be right back "),
            Rule {
                only_if_includes: "secret".to_owned(),
                scope: Scope::Others,
                ..str_rule("hi", "bye")
            },
        ];
        assert_eq!(
            apply_rules("brb", Scope::Mine, &string_rules, &[]),
            "be right back"
        );
        assert_eq!(
            apply_rules("hi there", Scope::Others, &string_rules, &[]),
            "hi there"
        );
        assert_eq!(
            apply_rules("hi secret", Scope::Others, &string_rules, &[]),
            "bye secret"
        );
        // Scope mismatch on myMessages does not run othersMessages rule.
        assert_eq!(
            apply_rules("hi secret", Scope::Mine, &string_rules, &[]),
            "hi secret"
        );
        // Rule tester (All) runs every scope.
        assert_eq!(
            apply_rules("brb hi secret", Scope::All, &string_rules, &[]),
            "be right back bye secret"
        );
    }

    #[test]
    fn regex_rules_parse_flags_and_skip_unsupported_patterns() {
        assert_eq!(split_regex("cat"), ("cat", "g"));
        assert_eq!(split_regex("/cat/i"), ("cat", "i"));
        assert_eq!(split_regex("/cat/"), ("cat", ""));
        assert_eq!(split_regex("//"), ("/", "g"));
        assert_eq!(split_regex("http://x.y"), ("http://x.y", "g"));

        let regex_rules = vec![
            Rule {
                scope: Scope::All,
                ..str_rule("/cat/i", "dog")
            },
            Rule {
                scope: Scope::All,
                ..str_rule(r"(\w+)-(\w+)", "$2:$1\\n!")
            },
            // Unsupported look-around is skipped cleanly.
            Rule {
                scope: Scope::All,
                ..str_rule("(?=x)y", "z")
            },
        ];
        assert_eq!(
            apply_rules("Cat cat a-b", Scope::Mine, &[], &regex_rules),
            "dog cat b:a\n!"
        );
        assert!(compile_regex("(?=x)y").is_err());
        assert!(is_exempt_channel(Some(1_102_784_112_584_040_479)));
        assert!(!is_exempt_channel(Some(42)));
    }

    #[test]
    fn export_and_import_json_merge_non_empty_rules() {
        let existing_str = json!([{"name": "n1", "find": "a", "replace": "b", "onlyIfIncludes": "", "scope": "myMessages"}, {"find": ""}]);
        let existing_rx = json!([]);
        let bytes = export_rules_json(&existing_str, &existing_rx);
        let imported_file = br#"{"stringRules":[{"find":"c","replace":"d","scope":"allMessages"},{"find":""}],"regexRules":[{"find":"/x/g","replace":"y"}]}"#;
        let (next_str, next_rx) =
            import_rules_json(imported_file, &existing_str, &existing_rx).unwrap();
        assert_eq!(next_str.as_array().unwrap().len(), 2);
        assert_eq!(next_str[0]["find"], "a");
        assert_eq!(next_str[1]["find"], "c");
        assert_eq!(next_str[1]["scope"], "allMessages");
        assert_eq!(next_rx.as_array().unwrap().len(), 1);
        assert!(import_rules_json(b"{}", &existing_str, &existing_rx).is_err());
        assert!(!bytes.is_empty());
    }
}
