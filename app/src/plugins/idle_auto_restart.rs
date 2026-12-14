//! IdleAutoRestart (`src/equicordplugins/idleAutoRestart/index.tsx`, GPL-3.0-or-later):
//! decides when idle duration justifies restarting the client outside voice calls.

/// Returns `true` when the client should trigger an idle relaunch now.
pub(crate) fn should_restart(
    plugin_on: bool,
    is_enabled: bool,
    idle_minutes: f64,
    idle_ms: u64,
    in_voice_call: bool,
    already_triggered: bool,
) -> bool {
    if !plugin_on || !is_enabled || in_voice_call || already_triggered {
        return false;
    }
    let minutes = idle_minutes.clamp(1.0, 1440.0);
    let threshold_ms = (minutes * 60_000.0).round() as u64;
    idle_ms >= threshold_ms
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skips_voice_calls_disabled_or_subthreshold_idle() {
        assert!(!should_restart(false, true, 30.0, 3_600_000, false, false));
        assert!(!should_restart(true, false, 30.0, 3_600_000, false, false));
        assert!(!should_restart(true, true, 30.0, 3_600_000, true, false));
        assert!(!should_restart(true, true, 30.0, 3_600_000, false, true));
        assert!(!should_restart(true, true, 30.0, 1_799_999, false, false));
        assert!(should_restart(true, true, 30.0, 1_800_000, false, false));
    }
}
