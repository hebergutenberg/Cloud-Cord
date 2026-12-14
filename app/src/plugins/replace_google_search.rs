//! ReplaceGoogleSearch (Vencord `src/plugins/replaceGoogleSearch`, GPL-3.0-or-later):
//! replaces the selected-text Google search action with configurable engines or an engine submenu.

pub(crate) const DEFAULT_ENGINES: [(&str, &str); 11] = [
    ("Google", "https://www.google.com/search?q="),
    ("DuckDuckGo", "https://duckduckgo.com/?q="),
    ("Brave", "https://search.brave.com/search?q="),
    ("Bing", "https://www.bing.com/search?q="),
    ("Yahoo", "https://search.yahoo.com/search?p="),
    ("Yandex", "https://yandex.com/search/?text="),
    ("GitHub", "https://github.com/search?q="),
    ("Reddit", "https://www.reddit.com/search?q="),
    ("Wikipedia", "https://wikipedia.org/w/index.php?search="),
    ("Startpage", "https://www.startpage.com/sp/search?query="),
    ("Kagi", "https://kagi.com/search?q="),
];

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Options {
    pub custom_engine_name: String,
    pub custom_engine_url: String,
    pub replacement_engine: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum SearchMenuMode {
    Direct { label: String, url_prefix: String },
    Submenu(Vec<(String, String)>),
}

pub(crate) fn resolve_menu_mode(options: &Options) -> SearchMenuMode {
    let custom_name = options.custom_engine_name.trim();
    let custom_url = options.custom_engine_url.trim();
    let has_custom = !custom_name.is_empty() && !custom_url.is_empty();

    let mut engines: Vec<(String, String)> = DEFAULT_ENGINES
        .iter()
        .map(|(name, url)| ((*name).to_owned(), (*url).to_owned()))
        .collect();
    if has_custom {
        if let Some(existing) = engines.iter_mut().find(|(name, _)| name == custom_name) {
            existing.1 = custom_url.to_owned();
        } else {
            engines.push((custom_name.to_owned(), custom_url.to_owned()));
        }
    }

    let rep = options.replacement_engine.trim();
    let valid_replacement = !rep.is_empty() && rep != "off" && !(rep == "custom" && !has_custom);
    if valid_replacement {
        let target_name = if rep == "custom" { custom_name } else { rep };
        if let Some((name, url)) = engines.into_iter().find(|(name, _)| name == target_name) {
            return SearchMenuMode::Direct {
                label: format!("Search with {name}"),
                url_prefix: url,
            };
        }
        return SearchMenuMode::Direct {
            label: "Search with Google".to_owned(),
            url_prefix: DEFAULT_ENGINES[0].1.to_owned(),
        };
    }

    SearchMenuMode::Submenu(engines)
}

fn encode_query(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(byte));
        } else {
            use std::fmt::Write;
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

pub(crate) fn search_url(url_prefix: &str, query: &str) -> String {
    format!("{url_prefix}{}", encode_query(query.trim()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_direct_custom_and_submenu_modes() {
        let submenu = resolve_menu_mode(&Options {
            replacement_engine: "off".to_owned(),
            ..Options::default()
        });
        match submenu {
            SearchMenuMode::Submenu(list) => assert_eq!(list.len(), 11),
            SearchMenuMode::Direct { .. } => panic!("expected submenu"),
        }

        let direct = resolve_menu_mode(&Options {
            replacement_engine: "DuckDuckGo".to_owned(),
            ..Options::default()
        });
        assert_eq!(
            direct,
            SearchMenuMode::Direct {
                label: "Search with DuckDuckGo".to_owned(),
                url_prefix: "https://duckduckgo.com/?q=".to_owned(),
            }
        );

        let custom = resolve_menu_mode(&Options {
            custom_engine_name: "KagiFast".to_owned(),
            custom_engine_url: "https://kagi.com/search?q=".to_owned(),
            replacement_engine: "custom".to_owned(),
        });
        assert_eq!(
            custom,
            SearchMenuMode::Direct {
                label: "Search with KagiFast".to_owned(),
                url_prefix: "https://kagi.com/search?q=".to_owned(),
            }
        );
        assert_eq!(
            search_url("https://duckduckgo.com/?q=", "  rust ui "),
            "https://duckduckgo.com/?q=rust%20ui"
        );
    }
}
