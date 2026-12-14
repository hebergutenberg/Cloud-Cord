//! Signature (Equicord `src/equicordplugins/signature`, GPL-3.0-or-later):
//! appends a configurable signature line to outgoing messages.

/// Formats and appends the signature to `content` unless `content` is empty or already ends with it.
pub(crate) fn append_signature(content: &str, name: &str, text_header: &str) -> String {
    let name = name.trim();
    if content.trim().is_empty() || name.is_empty() {
        return content.to_owned();
    }
    let header = text_header.trim();
    let suffix = if header.is_empty() {
        name.to_owned()
    } else {
        format!("{header} {name}")
    };
    if content.trim_end().ends_with(&suffix) {
        return content.to_owned();
    }
    format!("{}\n{suffix}", content.trim_end())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn appends_header_and_name_and_skips_empty_or_duplicate() {
        assert_eq!(
            append_signature("hello", "a chronic discord user", ">"),
            "hello\n> a chronic discord user"
        );
        assert_eq!(append_signature("hello", "me", ""), "hello\nme");
        assert_eq!(append_signature("", "me", ">"), "");
        assert_eq!(append_signature("hello\n> me", "me", ">"), "hello\n> me");
    }
}
