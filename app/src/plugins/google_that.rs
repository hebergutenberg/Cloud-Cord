//! GoogleThat (Equicord `src/equicordplugins/googleThat`, GPL-3.0-or-later):
//! builds formatted search engine query links for the `/googlethat` slash command.

pub(crate) const ENGINES: [(&str, &str); 10] = [
    ("Google", "https://www.google.com/search?q="),
    ("Bing", "https://www.bing.com/search?q="),
    ("Yahoo", "https://search.yahoo.com/search?p="),
    ("DuckDuckGo", "https://duckduckgo.com/?q="),
    ("Baidu", "https://www.baidu.com/s?wd="),
    ("Yandex", "https://yandex.com/search/?text="),
    ("Ecosia", "https://www.ecosia.org/search?q="),
    ("Ask", "https://www.ask.com/web?q="),
    ("AOL", "https://search.aol.com/aol/search?q="),
    ("LetMeGoogleThatForYou", "https://letmegooglethat.com/?q="),
];

/// Settings resolved by the UI hook for `GoogleThat`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Options {
    pub default_engine: String,
    pub custom_engine_url: String,
    pub hyperlink: bool,
    pub embed: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            default_engine: "Google".to_owned(),
            custom_engine_url: String::new(),
            hyperlink: false,
            embed: true,
        }
    }
}

/// Formats `query` according to `GoogleThat` `options`.
pub(crate) fn format_search_message(options: &Options, query: &str) -> String {
    let custom_url = options.custom_engine_url.trim();
    let prefix = if !custom_url.is_empty() {
        custom_url
    } else {
        ENGINES
            .iter()
            .find(|(name, _)| *name == options.default_engine)
            .map_or(ENGINES[0].1, |(_, url)| *url)
    };
    let encoded = percent_encode(query);
    let url = format!("{prefix}{encoded}");
    match (options.hyperlink, options.embed) {
        (true, false) => format!("[{query}](<{url}>)"),
        (true, true) => format!("[{query}]({url})"),
        (false, false) => format!("<{url}>"),
        (false, true) => url,
    }
}

fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.as_bytes() {
        match *byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(*byte as char);
            }
            _ => {
                use std::fmt::Write as _;
                let _ = write!(out, "%{byte:02X}");
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_search_links_for_default_custom_hyperlink_and_embed_options() {
        let mut options = Options::default();
        assert_eq!(
            format_search_message(&options, "rust lang"),
            "https://www.google.com/search?q=rust%20lang"
        );

        options.embed = false;
        options.default_engine = "DuckDuckGo".to_owned();
        assert_eq!(
            format_search_message(&options, "a&b"),
            "<https://duckduckgo.com/?q=a%26b>"
        );

        options.hyperlink = true;
        options.custom_engine_url = "https://kagi.com/search?q=".to_owned();
        assert_eq!(
            format_search_message(&options, "test"),
            "[test](<https://kagi.com/search?q=test>)"
        );
    }
}
