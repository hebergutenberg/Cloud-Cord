//! ToneIndicators (`src/equicordplugins/toneIndicators`, GPL-3.0-or-later):
//! highlights tone indicator tags and attaches their meaning tooltip on hover.

use crate::plugins::State;

const ID: &str = "ToneIndicators";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::ui) struct Settings {
    pub prefix: String,
    pub custom: String,
}

pub(super) fn read_in(state: &State) -> Option<Settings> {
    if !state.is_on(ID) {
        return None;
    }
    let prefix = state.value(ID, "prefix").as_str().unwrap_or("/").to_owned();
    let custom = state
        .value(ID, "customIndicators")
        .as_str()
        .unwrap_or_default()
        .to_owned();
    Some(Settings {
        prefix: if prefix.is_empty() {
            "/".to_owned()
        } else {
            prefix
        },
        custom,
    })
}

pub(in crate::ui) fn current() -> Option<Settings> {
    if crate::plugins::bypassed() {
        return None;
    }
    crate::plugins::with(read_in)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn off_state_and_settings_follow_tone_indicators() {
        assert_eq!(read_in(&State::default()), None);
        let mut state = State::default();
        state.set_enabled(ID, true);
        assert_eq!(
            read_in(&state),
            Some(Settings {
                prefix: "/".into(),
                custom: String::new(),
            })
        );
        state.set_value(ID, "prefix", &json!("!"));
        state.set_value(ID, "customIndicators", &json!("jk=Joking"));
        assert_eq!(
            read_in(&state),
            Some(Settings {
                prefix: "!".into(),
                custom: "jk=Joking".into(),
            })
        );
    }
}
