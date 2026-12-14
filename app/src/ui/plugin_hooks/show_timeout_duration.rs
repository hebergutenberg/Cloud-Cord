//! ShowTimeoutDuration UI hook (`app/src/plugins/show_timeout_duration.rs`):
//! upgrades timeout tooltip and optionally shows remaining duration inline beside the clock icon.

use crate::plugins::State;
use crate::plugins::show_timeout_duration::{DisplayStyle, remaining_display};
use chrono::{DateTime, Utc};

const ID: &str = "ShowTimeoutDuration";

fn style_in(state: &State) -> Option<DisplayStyle> {
    if !state.is_on(ID) {
        return None;
    }
    let raw = state.value(ID, "displayStyle");
    Some(DisplayStyle::from_setting(
        raw.as_str().unwrap_or("ssalggnikool"),
    ))
}

/// Returns `Some((optional_inline_label, tooltip_text))` when `ShowTimeoutDuration` is active and `until > now`.
pub(in crate::ui) fn display_for(
    until: DateTime<Utc>,
    now: DateTime<Utc>,
) -> Option<(Option<String>, String)> {
    if crate::plugins::bypassed() {
        return None;
    }
    let style = crate::plugins::with(style_in)?;
    let (countdown, tooltip) = remaining_display(until, now)?;
    let inline = (style == DisplayStyle::Inline).then_some(countdown);
    Some((inline, tooltip))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn resolves_display_style_when_enabled() {
        let mut state = State::default();
        assert!(style_in(&state).is_none());

        state.set_enabled(ID, true);
        assert_eq!(style_in(&state), Some(DisplayStyle::Inline));

        state.set_value(ID, "displayStyle", &json!("tooltip"));
        assert_eq!(style_in(&state), Some(DisplayStyle::Tooltip));
    }
}
