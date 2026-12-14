//! BetterBanReasons (`src/equicordplugins/betterBanReasons`, GPL-3.0-or-later):
//! prepends user-configured ban reason presets to the ban modal and maps their auto-delete durations.

use crate::plugins::State;
use crate::plugins::better_ban_reasons::{BanReasonEntry, delete_history_index, parse_reasons};
use serde_json::Value;

const ID: &str = "BetterBanReasons";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::ui) struct Config {
    pub custom: Vec<BanReasonEntry>,
    pub text_input_default: bool,
}

pub(super) fn read_in(state: &State) -> Option<Config> {
    if !state.is_on(ID) {
        return None;
    }
    let reasons = state.value(ID, "reasons");
    let custom = parse_reasons(&reasons);
    let text_input_default = state.value(ID, "isTextInputDefault") == Value::Bool(true);
    Some(Config {
        custom,
        text_input_default,
    })
}

pub(in crate::ui) fn config() -> Option<Config> {
    if crate::plugins::bypassed() {
        return None;
    }
    crate::plugins::with(read_in)
}

/// Combines custom reasons before `stock`, preserving `"Other"` as the final entry.
pub(in crate::ui) fn combined_reasons(cfg: Option<&Config>, stock: &[&str]) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(cfg) = cfg {
        for entry in &cfg.custom {
            out.push(entry.text.clone());
        }
    }
    for item in stock {
        out.push((*item).to_owned());
    }
    out
}

/// Default radio selection when the Ban dialog opens.
pub(in crate::ui) fn initial_option(cfg: Option<&Config>, total_options: usize) -> Option<usize> {
    let cfg = cfg?;
    if !cfg.text_input_default || total_options == 0 {
        return None;
    }
    Some(total_options - 1)
}

/// Resolves the `delete_history` index override when selecting reason option `idx`, if any.
pub(in crate::ui) fn delete_override(
    cfg: Option<&Config>,
    idx: usize,
    delete_options: &[(i64, &str)],
) -> Option<usize> {
    let cfg = cfg?;
    let entry = cfg.custom.get(idx)?;
    let secs = entry.delete_seconds?;
    delete_history_index(secs, delete_options)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn off_state_and_custom_reasons_follow_settings() {
        let stock = ["Spam", "Compromised", "Harassment", "Other"];
        let deletes = [(0, "None"), (3600, "1h"), (86400, "24h")];

        let mut state = State::default();
        assert_eq!(read_in(&state), None);
        assert_eq!(
            combined_reasons(None, &stock),
            vec!["Spam", "Compromised", "Harassment", "Other"]
        );
        assert_eq!(initial_option(None, 4), None);

        state.set_enabled(ID, true);
        state.set_value(
            ID,
            "reasons",
            &json!([{ "text": "Raiding", "deleteSeconds": 86400 }]),
        );
        state.set_value(ID, "isTextInputDefault", &json!(true));
        let cfg = read_in(&state).unwrap();
        let list = combined_reasons(Some(&cfg), &stock);
        assert_eq!(list[0], "Raiding");
        assert_eq!(list.last().map(String::as_str), Some("Other"));
        assert_eq!(initial_option(Some(&cfg), list.len()), Some(4));
        assert_eq!(delete_override(Some(&cfg), 0, &deletes), Some(2));
        assert_eq!(delete_override(Some(&cfg), 1, &deletes), None);
    }
}
