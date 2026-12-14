//! SecretRingToneEnabler (`src/plugins/secretRingTone`, GPL-3.0-or-later):
//! forces the secret ringtone variant (`call_ringing_beat` or `call_ringing_snow_halation`).

use crate::plugins::State;
use serde_json::Value;

const ID: &str = "SecretRingToneEnabler";

pub(super) fn ringtone_in(state: &State, pick: u32) -> Option<&'static str> {
    if !state.is_on(ID) {
        return None;
    }
    let only_snow = state.value(ID, "onlySnow") == Value::Bool(true);
    Some(if only_snow || !pick.is_multiple_of(2) {
        "call_ringing_snow_halation"
    } else {
        "call_ringing_beat"
    })
}

pub(in crate::ui) fn ringtone_override(pick: u32) -> Option<&'static str> {
    if crate::plugins::bypassed() {
        return None;
    }
    crate::plugins::with(|state| ringtone_in(state, pick))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_state_and_only_snow_follow_secret_ringtone() {
        assert_eq!(ringtone_in(&State::default(), 0), None);
        let mut state = State::default();
        state.set_enabled(ID, true);
        assert_eq!(ringtone_in(&state, 0), Some("call_ringing_beat"));
        assert_eq!(ringtone_in(&state, 1), Some("call_ringing_snow_halation"));
        state.set_value(ID, "onlySnow", &Value::Bool(true));
        assert_eq!(ringtone_in(&state, 0), Some("call_ringing_snow_halation"));
    }
}
