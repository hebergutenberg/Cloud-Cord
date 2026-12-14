//! ShikiCodeblocks UI hooks: VSCode palette resolution, token recoloring, custom JSON theme download,
//! background opacity, and language header/devicon badge (Vencord `src/plugins/shikiCodeblocks.desktop`, GPL-3.0-or-later).

use super::super::Root;
use crate::net::Request;
use crate::plugins::State;
use crate::plugins::shiki_codeblocks::{
    DARK_PLUS_URL, ID, LanguageBadge, ThemePalette, cached_remote_palette, language_badge,
    language_ignored, parse_theme_json, preset_palette, store_remote_palette,
};
use dc_markdown::highlight::Token;
use gpui::{Context, Hsla, Rgba};
use std::collections::HashSet;
use std::sync::{LazyLock, Mutex};

const THEME_KEY_PREFIX: &str = "shiki-theme:";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::ui) enum DeviconMode {
    Disabled,
    Greyscale,
    Color,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HighlighterMode {
    Never,
    Secondary,
    Primary,
    Always,
}

#[derive(Clone, Debug)]
pub(in crate::ui) struct CodeBlockTheme {
    pub background: Hsla,
    pub foreground: Hsla,
    pub palette: ThemePalette,
    pub devicon_mode: DeviconMode,
    pub language_badge: Option<LanguageBadge>,
    pub use_shiki_tokens: bool,
}

static REQUESTED_URLS: LazyLock<Mutex<HashSet<String>>> =
    LazyLock::new(|| Mutex::new(HashSet::new()));

fn on() -> bool {
    !crate::plugins::bypassed() && crate::plugins::with(|s| s.is_on(ID))
}

fn text_of(state: &State, key: &str) -> String {
    state.value(ID, key).as_str().unwrap_or("").to_owned()
}

fn num_of(state: &State, key: &str) -> f64 {
    state.value(ID, key).as_f64().unwrap_or(100.0)
}

fn rgb_hsla(rgb: u32, alpha: f32) -> Hsla {
    Rgba {
        r: ((rgb >> 16) & 0xff) as f32 / 255.0,
        g: ((rgb >> 8) & 0xff) as f32 / 255.0,
        b: (rgb & 0xff) as f32 / 255.0,
        a: alpha.clamp(0.0, 1.0),
    }
    .into()
}

pub(in crate::ui) fn shiki_code_theme(language: Option<&str>) -> Option<CodeBlockTheme> {
    if !on() {
        return None;
    }
    let (theme_url, custom_url, hl_str, ignored_csv, devicon_str, opacity_pct) =
        crate::plugins::with(|state| {
            (
                text_of(state, "theme"),
                text_of(state, "customTheme"),
                text_of(state, "tryDiscordHighlighter"),
                text_of(state, "ignoredLanguages"),
                text_of(state, "useDevIcon"),
                num_of(state, "bgOpacity"),
            )
        });

    if language_ignored(language, &ignored_csv) {
        return None;
    }

    let custom_clean = custom_url.trim().to_owned();
    let active_url = if !custom_clean.is_empty() {
        custom_clean
    } else if !theme_url.trim().is_empty() {
        theme_url
    } else {
        DARK_PLUS_URL.to_owned()
    };

    let palette = cached_remote_palette(&active_url).unwrap_or_else(|| preset_palette(&active_url));
    let highlighter_mode = match hl_str.as_str() {
        "NEVER" => HighlighterMode::Never,
        "PRIMARY" => HighlighterMode::Primary,
        "ALWAYS" => HighlighterMode::Always,
        _ => HighlighterMode::Secondary,
    };
    let devicon_mode = match devicon_str.as_str() {
        "DISABLED" => DeviconMode::Disabled,
        "COLOR" => DeviconMode::Color,
        _ => DeviconMode::Greyscale,
    };
    let badge = language.and_then(language_badge);
    let use_shiki_tokens = match highlighter_mode {
        HighlighterMode::Never => true,
        HighlighterMode::Secondary => true,
        HighlighterMode::Primary => badge.is_none(),
        HighlighterMode::Always => false,
    };
    let alpha = (opacity_pct as f32 / 100.0).clamp(0.0, 1.0);
    Some(CodeBlockTheme {
        background: rgb_hsla(palette.bg, alpha),
        foreground: rgb_hsla(palette.fg, 1.0),
        palette,
        devicon_mode,
        language_badge: badge,
        use_shiki_tokens,
    })
}

pub(in crate::ui) fn token_hsla(theme: &CodeBlockTheme, token: Token) -> Hsla {
    let hex = match token {
        Token::Plain => theme.palette.fg,
        Token::Keyword => theme.palette.keyword,
        Token::Title => theme.palette.title,
        Token::Namespace => theme.palette.namespace,
        Token::String => theme.palette.string,
        Token::Number => theme.palette.number,
        Token::Comment => theme.palette.comment,
        Token::Type => theme.palette.type_name,
    };
    rgb_hsla(hex, 1.0)
}

impl Root {
    pub(in crate::ui) fn shiki_ensure_custom_theme(&self) {
        if !on() {
            return;
        }
        let url = crate::plugins::with(|state| text_of(state, "customTheme"));
        let trimmed = url.trim().to_owned();
        if !trimmed.starts_with("https://") && !trimmed.starts_with("http://") {
            return;
        }
        if cached_remote_palette(&trimmed).is_some() {
            return;
        }
        let Ok(mut requested) = REQUESTED_URLS.lock() else {
            return;
        };
        if !requested.insert(trimmed.clone()) {
            return;
        }
        let _ = self.requests.send(Request::PluginFetchBytes {
            key: format!("{THEME_KEY_PREFIX}{trimmed}"),
            url: trimmed,
        });
    }

    pub(in crate::ui) fn shiki_fetched(
        &mut self,
        key: &str,
        body: &serde_json::Value,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(url) = key.strip_prefix(THEME_KEY_PREFIX) else {
            return false;
        };
        if let Some(b64) = body["b64"].as_str() {
            use base64::Engine as _;
            if let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(b64)
                && let Some(palette) = parse_theme_json(&bytes)
            {
                store_remote_palette(url, palette);
                cx.notify();
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_state_returns_no_shiki_theme() {
        assert!(!on());
        assert!(shiki_code_theme(Some("rust")).is_none());
    }
}
