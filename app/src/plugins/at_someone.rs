//! AtSomeone (Equicord `src/equicordplugins/atSomeone`, GPL-3.0-or-later):
//! expands `@someone` in outgoing messages to a random member mention (`<@user_id>`).

use dc_state::Id;

/// Replaces every standalone `@someone` token in `content` with `<@id>` picked from `candidates`.
pub(crate) fn replace_at_someone_with<F>(content: &str, candidates: &[Id], mut pick: F) -> String
where
    F: FnMut(usize) -> usize,
{
    if candidates.is_empty() || !content.contains("@someone") {
        return content.to_owned();
    }
    let bytes = content.as_bytes();
    let needle = b"@someone";
    let mut out = String::with_capacity(content.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i..].starts_with(needle) {
            let before_ok = i == 0 || {
                let prev = content[..i].chars().next_back().unwrap_or(' ');
                !prev.is_alphanumeric() && prev != '_' && prev != '\\'
            };
            let after_idx = i + needle.len();
            let after_ok = after_idx == bytes.len() || {
                let next = content[after_idx..].chars().next().unwrap_or(' ');
                !next.is_alphanumeric() && next != '_'
            };
            if before_ok && after_ok {
                let chosen = candidates[pick(candidates.len()) % candidates.len()];
                out.push_str(&format!("<@{chosen}>"));
                i = after_idx;
                continue;
            }
        }
        let ch = content[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replaces_standalone_tokens_only() {
        let members = [10, 20, 30];
        let mut next = 0usize;
        let result = replace_at_someone_with(
            "hi @someone and (@someone)! ignore email@someone.com and @someoneelse \\@someone",
            &members,
            |len| {
                let idx = next % len;
                next += 1;
                idx
            },
        );
        assert_eq!(
            result,
            "hi <@10> and (<@20>)! ignore email@someone.com and @someoneelse \\@someone"
        );
    }

    #[test]
    fn empty_candidates_leaves_message_unchanged() {
        assert_eq!(
            replace_at_someone_with("hi @someone", &[], |_| 0),
            "hi @someone"
        );
    }
}
