//! PolishWording UI hook (`app/src/plugins/polish_wording.rs`).

use crate::plugins::State;
use crate::plugins::polish_wording::{Options, polish_message};
use serde_json::Value;
use std::cell::Cell;

const ID: &str = "PolishWording";

thread_local! {
    static ROLL_STATE: Cell<u64> = const { Cell::new(0x9e37_79b9_7f4a_7c15) };
}

fn next_roll() -> u8 {
    ROLL_STATE.with(|cell| {
        let next = cell.get().wrapping_mul(6364136223846793005).wrapping_add(1);
        cell.set(next);
        ((next >> 32) % 100) as u8
    })
}

fn options_in(state: &State) -> Option<Options> {
    if !state.is_on(ID) {
        return None;
    }
    let freq = state
        .value(ID, "fixPunctuationFrequency")
        .as_f64()
        .unwrap_or(100.0)
        .clamp(0.0, 100.0)
        .round() as u8;
    Some(Options {
        quick_disable: state.value(ID, "quickDisable") == Value::Bool(true),
        blocked_words: state
            .value(ID, "blockedWords")
            .as_str()
            .unwrap_or("")
            .to_owned(),
        fix_apostrophes: state.value(ID, "fixApostrophes") != Value::Bool(false),
        expand_contractions: state.value(ID, "expandContractions") == Value::Bool(true),
        fix_capitalization: state.value(ID, "fixCapitalization") == Value::Bool(true),
        fix_punctuation: state.value(ID, "fixPunctuation") == Value::Bool(true),
        fix_punctuation_frequency: freq,
    })
}

/// Applies `PolishWording` before sending if enabled.
pub(crate) fn polish_wording_send(content: &str) -> String {
    if crate::plugins::bypassed() {
        return content.to_owned();
    }
    let Some(options) = crate::plugins::with(options_in) else {
        return content.to_owned();
    };
    polish_message(content, &options, next_roll())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_all_seven_settings_and_returns_none_when_off() {
        let mut state = State::default();
        assert!(options_in(&state).is_none());
        state.set_enabled(ID, true);
        let defaults = options_in(&state).expect("enabled");
        assert!(defaults.fix_apostrophes);
        assert!(!defaults.quick_disable);
        assert!(!defaults.expand_contractions);
        assert!(!defaults.fix_capitalization);
        assert!(!defaults.fix_punctuation);
        assert_eq!(defaults.fix_punctuation_frequency, 100);
        assert!(defaults.blocked_words.is_empty());
    }
}
