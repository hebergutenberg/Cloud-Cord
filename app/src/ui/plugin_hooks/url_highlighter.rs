//! UrlHighlighter (`src/equicordplugins/urlHighlighter`, GPL-3.0-or-later):
//! highlights message and embed links matching configurable glob patterns.

use crate::plugins::State;
use crate::plugins::url_highlighter::{CompiledPattern, match_url, parse_patterns};
use gpui::Hsla;
use serde_json::Value;
use std::cell::Cell;

const ID: &str = "UrlHighlighter";

thread_local! {
    static IN_EMBED: Cell<bool> = const { Cell::new(false) };
}

/// Runs `f` with the embed-context marker set so `highlightEmbeds` gates embed links accurately.
pub(in crate::ui) fn with_embed<T>(f: impl FnOnce() -> T) -> T {
    let prev = IN_EMBED.with(|c| {
        let old = c.get();
        c.set(true);
        old
    });
    let out = f();
    IN_EMBED.with(|c| c.set(prev));
    out
}

#[derive(Clone, Debug)]
pub(super) struct Config {
    pub patterns: Vec<CompiledPattern>,
    pub bold_urls: bool,
    pub highlight_embeds: bool,
}

pub(super) fn read_in(state: &State) -> Option<Config> {
    if !state.is_on(ID) {
        return None;
    }
    let raw_patterns = state.value(ID, "patterns");
    let patterns = parse_patterns(&raw_patterns);
    let bold_urls = state.value(ID, "boldUrls") == Value::Bool(true);
    let highlight_embeds = state.value(ID, "highlightEmbeds") == Value::Bool(true);
    Some(Config {
        patterns,
        bold_urls,
        highlight_embeds,
    })
}

/// Returns `Some((highlight_color, bold))` when a link `href` with display text `title` matches an active pattern.
pub(in crate::ui) fn link_style(href: &str, title: &str) -> Option<(Hsla, bool)> {
    if crate::plugins::bypassed() {
        return None;
    }
    let cfg = crate::plugins::with(read_in)?;
    let in_embed = IN_EMBED.with(Cell::get);
    if !cfg.highlight_embeds && (in_embed || href != title) {
        return None;
    }
    let color = match_url(href, &cfg.patterns)?;
    Some((color, cfg.bold_urls))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plugins::url_highlighter::parse_hex_color;
    use serde_json::json;

    #[test]
    fn off_state_patterns_bold_and_embed_flags() {
        let mut state = State::default();
        assert!(read_in(&state).is_none());

        state.set_enabled(ID, true);
        state.set_value(
            ID,
            "patterns",
            &json!([{ "pattern": "*.example.org/*", "color": "#22cc88" }]),
        );
        state.set_value(ID, "boldUrls", &json!(true));
        let cfg = read_in(&state).unwrap();
        assert!(cfg.bold_urls);
        assert!(!cfg.highlight_embeds);
        assert_eq!(
            match_url("https://docs.example.org/guide", &cfg.patterns),
            Some(parse_hex_color("#22cc88"))
        );

        state.set_value(ID, "highlightEmbeds", &json!(true));
        assert!(read_in(&state).unwrap().highlight_embeds);
    }
}
