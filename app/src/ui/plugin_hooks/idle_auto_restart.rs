//! IdleAutoRestart (`src/equicordplugins/idleAutoRestart/index.tsx`, GPL-3.0-or-later):
//! relaunches the application after sustained system inactivity when not in a voice call.

use super::super::Root;
use crate::plugins::State;
use crate::plugins::idle_auto_restart::should_restart;
use gpui::Context;
use serde_json::Value;
use std::sync::atomic::{AtomicBool, Ordering};

const ID: &str = "IdleAutoRestart";
static TRIGGERED: AtomicBool = AtomicBool::new(false);

fn read_in(state: &State) -> Option<(bool, f64)> {
    if !state.is_on(ID) {
        return None;
    }
    let is_enabled = state.value(ID, "isEnabled") != Value::Bool(false);
    let idle_minutes = state.value(ID, "idleMinutes").as_f64().unwrap_or(30.);
    Some((is_enabled, idle_minutes))
}

impl Root {
    /// Checked on every 10-second `idle_beat`: restarts once idle duration exceeds `idleMinutes` outside VC.
    pub(in crate::ui) fn idle_auto_restart_check(
        &self,
        system_idle_ms: u64,
        cx: &mut Context<Self>,
    ) {
        if crate::plugins::bypassed() || crate::storage::is_capture_run() {
            return;
        }
        let Some((is_enabled, idle_minutes)) = crate::plugins::with(read_in) else {
            return;
        };
        let in_vc = self.call.is_some();
        let already = TRIGGERED.load(Ordering::Relaxed);
        if !should_restart(
            true,
            is_enabled,
            idle_minutes,
            system_idle_ms,
            in_vc,
            already,
        ) {
            return;
        }
        if TRIGGERED
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return;
        }
        if let Ok(exe) = std::env::current_exe() {
            let _ = std::process::Command::new(exe).spawn();
            cx.quit();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn off_state_and_minutes_follow_idle_auto_restart() {
        let mut state = State::default();
        assert_eq!(read_in(&state), None);
        state.set_enabled(ID, true);
        assert_eq!(read_in(&state), Some((true, 30.0)));
        state.set_value(ID, "isEnabled", &json!(false));
        state.set_value(ID, "idleMinutes", &json!(15));
        assert_eq!(read_in(&state), Some((false, 15.0)));
    }
}
