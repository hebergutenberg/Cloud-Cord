//! BetterDiscord / Vencord `.theme.css` metadata header parser (`/** @name ... @author ... */`).

use serde::{Deserialize, Serialize};

/// Parsed BetterDiscord / Vencord theme metadata from the leading comment block.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThemeMeta {
    pub name: String,
    pub author: String,
    pub version: String,
    pub description: String,
    pub source: Option<String>,
    pub website: Option<String>,
    pub invite: Option<String>,
    pub author_link: Option<String>,
}

/// Parses a BetterDiscord / Vencord metadata comment block at the start of `css`.
/// Falls back to `fallback_name` when `@name` is absent.
pub fn parse_meta(css: &str, fallback_name: &str) -> ThemeMeta {
    let mut meta = ThemeMeta {
        name: fallback_name.to_owned(),
        ..Default::default()
    };

    let trimmed = css.trim_start_matches('\u{feff}').trim_start();
    let Some(rest) = trimmed.strip_prefix("/*") else {
        return meta;
    };
    let Some(end) = rest.find("*/") else {
        return meta;
    };
    let block = &rest[..end];

    for raw_line in block.lines() {
        let line = raw_line
            .trim()
            .trim_start_matches('*')
            .trim();
        let Some(tag_rest) = line.strip_prefix('@') else {
            continue;
        };
        let mut parts = tag_rest.splitn(2, char::is_whitespace);
        let key = parts.next().unwrap_or("").trim().to_ascii_lowercase();
        let val = parts.next().unwrap_or("").trim();
        if val.is_empty() {
            continue;
        }
        match key.as_str() {
            "name" => meta.name = val.to_owned(),
            "author" => meta.author = val.to_owned(),
            "version" => meta.version = val.to_owned(),
            "description" => meta.description = val.to_owned(),
            "source" => meta.source = Some(val.to_owned()),
            "website" => meta.website = Some(val.to_owned()),
            "invite" => meta.invite = Some(val.to_owned()),
            "authorlink" => meta.author_link = Some(val.to_owned()),
            _ => {}
        }
    }

    if meta.name.trim().is_empty() {
        meta.name = fallback_name.to_owned();
    }
    meta
}

#[cfg(test)]
mod tests {
    use super::parse_meta;

    #[test]
    fn parses_standard_betterdiscord_header() {
        let css = r#"/**
 * @name midnight
 * @description a dark, customizable discord theme.
 * @author refact0r
 * @version 2.1.1
 * @invite nz87hXyvcy
 * @website https://github.com/refact0r/midnight-discord
 * @source https://github.com/refact0r/midnight-discord/blob/master/themes/midnight.theme.css
 * @authorLink https://www.refact0r.dev
 */
:root { --bg-4: #111; }"#;
        let meta = parse_meta(css, "fallback");
        assert_eq!(meta.name, "midnight");
        assert_eq!(meta.author, "refact0r");
        assert_eq!(meta.version, "2.1.1");
        assert_eq!(meta.description, "a dark, customizable discord theme.");
        assert_eq!(meta.invite.as_deref(), Some("nz87hXyvcy"));
        assert_eq!(
            meta.website.as_deref(),
            Some("https://github.com/refact0r/midnight-discord")
        );
        assert_eq!(meta.author_link.as_deref(), Some("https://www.refact0r.dev"));
    }

    #[test]
    fn falls_back_when_no_header_present() {
        let meta = parse_meta(":root { --brand-500: #fff; }", "custom");
        assert_eq!(meta.name, "custom");
        assert!(meta.author.is_empty());
    }
}
