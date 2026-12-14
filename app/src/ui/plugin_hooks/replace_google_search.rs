//! ReplaceGoogleSearch UI hook (`app/src/plugins/replace_google_search.rs`):
//! resolves custom search engine or submenu mode for selected-text Search actions.

use crate::plugins::State;
use crate::plugins::replace_google_search::{
    Options, SearchMenuMode, resolve_menu_mode, search_url,
};

const ID: &str = "ReplaceGoogleSearch";

fn options_in(state: &State) -> Option<Options> {
    if !state.is_on(ID) {
        return None;
    }
    let name = state.value(ID, "customEngineName");
    let url = state.value(ID, "customEngineURL");
    let replacement = state.value(ID, "replacementEngine");
    Some(Options {
        custom_engine_name: name.as_str().unwrap_or("").to_owned(),
        custom_engine_url: url.as_str().unwrap_or("").to_owned(),
        replacement_engine: replacement.as_str().unwrap_or("off").to_owned(),
    })
}

pub(in crate::ui) fn menu_mode() -> Option<SearchMenuMode> {
    if crate::plugins::bypassed() {
        return None;
    }
    crate::plugins::with(options_in).map(|opts| resolve_menu_mode(&opts))
}

/// Returns the URL to open when triggering direct search (falls back to Google when plugin is off).
pub(in crate::ui) fn direct_search_url(query: &str) -> String {
    if let Some(SearchMenuMode::Direct { url_prefix, .. }) = menu_mode() {
        return search_url(&url_prefix, query);
    }
    search_url("https://www.google.com/search?q=", query)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn off_state_keeps_default_google_search() {
        let mut state = State::default();
        assert!(options_in(&state).is_none());

        state.set_enabled(ID, true);
        state.set_value(ID, "replacementEngine", &json!("Brave"));
        let opts = options_in(&state).unwrap();
        assert_eq!(opts.replacement_engine, "Brave");
    }
}
