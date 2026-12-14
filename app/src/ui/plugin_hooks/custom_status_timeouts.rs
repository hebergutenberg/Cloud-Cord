//! CustomStatusTimeouts UI hook (`app/src/plugins/custom_status_timeouts.rs`).

use crate::plugins::State;
use crate::plugins::custom_status_timeouts::{ID, Options, TimeoutChoice, duration_choices};

fn choices_from_state(state: &State, base: &[(&str, Option<u64>)]) -> Option<Vec<TimeoutChoice>> {
    if !state.is_on(ID) {
        return None;
    }
    let show_forever = state.value(ID, "showForeverOnTop");
    let secs = state.value(ID, "extraSeconds");
    let mins = state.value(ID, "extraMinutes");
    let hours = state.value(ID, "extraHours");
    let days = state.value(ID, "extraDays");
    let options = Options {
        show_forever_on_top: show_forever.as_bool().unwrap_or(true),
        extra_seconds: secs.as_str().unwrap_or("15, 30, 45").to_owned(),
        extra_minutes: mins.as_str().unwrap_or("5, 10, 30").to_owned(),
        extra_hours: hours.as_str().unwrap_or("2, 4, 6, 12").to_owned(),
        extra_days: days.as_str().unwrap_or("1, 2").to_owned(),
    };
    Some(duration_choices(base, &options))
}

/// Returns the custom duration choices when `CustomStatusTimeouts` is active, else `None`.
pub(in crate::ui) fn choices(base: &[(&str, Option<u64>)]) -> Option<Vec<TimeoutChoice>> {
    if crate::plugins::bypassed() {
        return None;
    }
    crate::plugins::with(|state| choices_from_state(state, base))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    #[test]
    fn off_state_preserves_base_durations() {
        let mut state = State::default();
        assert!(choices_from_state(&state, &[("Forever", None)]).is_none());

        state.set_enabled(ID, true);
        state.set_value(ID, "showForeverOnTop", &Value::Bool(false));
        let built = choices_from_state(&state, &[("Forever", None)]).expect("enabled");
        assert_eq!(built.last().and_then(|c| c.duration_ms), None);
    }
}
