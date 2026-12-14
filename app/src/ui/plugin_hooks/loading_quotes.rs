//! LoadingQuotes (`src/plugins/loadingQuotes`, GPL-3.0-or-later):
//! replaces the startup loading screen's tips with plugin presets and custom delimiter-separated quotes.

use crate::plugins::State;
use crate::plugins::loading_quotes::{QuoteChoice, Settings, pick_quote};
use serde_json::Value;

const ID: &str = "LoadingQuotes";

pub(super) fn read_in(state: &State) -> Option<Settings> {
    if !state.is_on(ID) {
        return None;
    }
    let replace_events = state.value(ID, "replaceEvents") != Value::Bool(false);
    let enable_plugin_preset_quotes =
        state.value(ID, "enablePluginPresetQuotes") != Value::Bool(false);
    let enable_discord_preset_quotes =
        state.value(ID, "enableDiscordPresetQuotes") == Value::Bool(true);
    let additional_quotes = match state.value(ID, "additionalQuotes") {
        Value::String(s) => s,
        _ => String::new(),
    };
    let additional_quotes_delimiter = match state.value(ID, "additionalQuotesDelimiter") {
        Value::String(s) => s,
        _ => "|".to_owned(),
    };
    Some(Settings {
        replace_events,
        enable_plugin_preset_quotes,
        enable_discord_preset_quotes,
        additional_quotes,
        additional_quotes_delimiter,
    })
}

/// Resolves either an official tip index (`Ok(idx)`) or a custom quote string (`Err(text)`).
pub(in crate::ui) fn select_tip(official_count: usize, seed: usize) -> Result<usize, String> {
    if crate::plugins::bypassed() {
        return Ok(seed % official_count.max(1));
    }
    let Some(cfg) = crate::plugins::with(read_in) else {
        return Ok(seed % official_count.max(1));
    };
    // CloudCord renders official static loading tips (no event overrides), so `replaceEvents` lets custom pool run.
    let _ = cfg.replace_events;
    match pick_quote(&cfg, official_count, seed) {
        QuoteChoice::Official(idx) => Ok(idx),
        QuoteChoice::Custom(text) => Err(text.to_owned()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn off_state_and_custom_quotes_settings() {
        let mut state = State::default();
        assert_eq!(read_in(&state), None);
        state.set_enabled(ID, true);
        let cfg = read_in(&state).unwrap();
        assert!(cfg.replace_events);
        assert!(cfg.enable_plugin_preset_quotes);
        assert!(!cfg.enable_discord_preset_quotes);
        assert_eq!(cfg.additional_quotes_delimiter, "|");

        state.set_value(ID, "additionalQuotes", &json!("one~two"));
        state.set_value(ID, "additionalQuotesDelimiter", &json!("~"));
        state.set_value(ID, "enableDiscordPresetQuotes", &json!(true));
        let updated = read_in(&state).unwrap();
        assert!(updated.enable_discord_preset_quotes);
        assert_eq!(updated.additional_quotes, "one~two");
        assert_eq!(updated.additional_quotes_delimiter, "~");
    }
}
