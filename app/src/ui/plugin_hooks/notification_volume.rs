//! NotificationVolume (Vencord `src/plugins/notificationVolume`, GPL-3.0-or-later):
//! scales notification and UI sound volume independently from voice output volume.

use crate::plugins::State;

const ID: &str = "NotificationVolume";

pub(super) fn factor_in(state: &State) -> Option<f32> {
    if !state.is_on(ID) {
        return None;
    }
    let pct = state
        .value(ID, "notificationVolume")
        .as_f64()
        .unwrap_or(100.0)
        .clamp(0.0, 100.0);
    Some((pct / 100.0) as f32)
}

/// Returns the notification volume multiplier (`0.0..=1.0`), or `None` when disabled.
pub(crate) fn notification_volume_factor() -> Option<f32> {
    if crate::plugins::bypassed() {
        return None;
    }
    let factor = crate::plugins::with(factor_in)?;
    crate::plugins::note(ID);
    Some(factor)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn off_state_keeps_none_and_on_scales_slider_value() {
        let off = State::default();
        assert_eq!(factor_in(&off), None);

        let mut on = State::default();
        on.set_enabled(ID, true);
        assert_eq!(factor_in(&on), Some(1.0));
        on.set_value(ID, "notificationVolume", &json!(25));
        assert_eq!(factor_in(&on), Some(0.25));
        on.set_value(ID, "notificationVolume", &json!(0));
        assert_eq!(factor_in(&on), Some(0.0));
    }
}
