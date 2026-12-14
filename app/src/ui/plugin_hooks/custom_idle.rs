//! CustomIdle (Vencord `src/plugins/customIdle`, GPL-3.0-or-later): how long without activity makes the account idle,
//! and staying idle when you come back until you say so. Not part of the pinned client.
//!
//! The original patches `IdleStore` (module 885576): `Date.now() - h > 6e5` takes `getIdleTimeout()` (`idleTimeout`
//! minutes, never at 0), the AFK limit loses its ten-minute cap (`Math.min(e * SECOND, 6e5)` becomes `e * SECOND`), and
//! the store's `dispatch({type: "IDLE", idle: false})` becomes `handleOnline`: with `remainInIdle` a notice
//! ("Welcome back! ...", button "Exit idle") is queued unless it already shows or waits, and the account stays idle
//! until the button is pressed. The store asks again on each of its ten-second beats, so a closed notice comes back on
//! the next activity.

use super::super::Root;
use super::plugin_notifications::NoticeAction;
use crate::idle::{Idle, Limit};
use crate::plugins::State;
use gpui::Context;
use serde_json::Value;

const ID: &str = "CustomIdle";
/// `backOnlineMessage`.
pub(super) const BACK_ONLINE: &str =
    "Welcome back! Click the button to go online. Click the X to stay idle until reload.";

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Settings {
    pub limit: Limit,
    pub remain: bool,
}

impl Settings {
    pub(super) fn read(state: &State) -> Option<Self> {
        if !state.is_on(ID) {
            return None;
        }
        let minutes = state.value(ID, "idleTimeout").as_f64().unwrap_or(10.);
        Some(Self {
            // `idleTimeout === 0 ? Infinity : idleTimeout * 60000`.
            limit: Limit {
                idle_after_ms: (minutes != 0.).then_some((minutes * 60_000.) as u64),
                afk_capped: false,
            },
            remain: state.value(ID, "remainInIdle") == Value::Bool(true),
        })
    }
}

fn current() -> Option<Settings> {
    if crate::plugins::bypassed() {
        return None;
    }
    crate::plugins::with(Settings::read)
}

/// The idle limit of this beat: the plugin's, or the store's own.
pub(in crate::ui) fn custom_idle_limit() -> Limit {
    current().map_or(Limit::OFFICIAL, |settings| settings.limit)
}

/// `handleOnline`: going from `before` (idle) to `after` (active) with `remainInIdle` keeps the account idle.
pub(super) fn held(settings: Option<Settings>, before: Idle, after: Idle) -> Option<Idle> {
    let remain = settings.is_some_and(|settings| settings.remain);
    (remain && before.since_ms.is_some() && after.since_ms.is_none()).then_some(before)
}

impl Root {
    /// The idle reading this beat keeps: `after`, unless CustomIdle holds the account idle, in which case its notice
    /// is queued (once).
    pub(in crate::ui) fn custom_idle_hold(
        &mut self,
        before: Idle,
        after: Idle,
        cx: &mut Context<Self>,
    ) -> Idle {
        let Some(kept) = held(current(), before, after) else {
            return after;
        };
        if !self.plugin_notice_queued(BACK_ONLINE) {
            self.plugin_notice_with(
                BACK_ONLINE.to_owned(),
                "Exit idle".to_owned(),
                NoticeAction::ExitIdle,
                cx,
            );
        }
        kept
    }

    /// "Exit idle": `dispatch({type: "IDLE", idle: false})`.
    pub(in crate::ui) fn custom_idle_exit(&mut self, cx: &mut Context<Self>) {
        self.note_activity();
        self.leave_idle(cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn on(change: impl FnOnce(&mut State)) -> Option<Settings> {
        let mut state = State::default();
        state.set_enabled(ID, true);
        change(&mut state);
        Settings::read(&state)
    }

    #[test]
    fn the_limit_follows_idle_timeout_and_zero_never_idles() {
        assert!(Settings::read(&State::default()).is_none());
        let ten = on(|_| {}).unwrap();
        assert_eq!(ten.limit.idle_after_ms, Some(600_000));
        assert!(!ten.limit.afk_capped && ten.remain);
        let never = on(|state| {
            state.set_value(ID, "idleTimeout", &json!(0));
        })
        .unwrap();
        assert_eq!(never.limit.idle_after_ms, None);
        // An hour of quiet with the limit off: not idle; AFK no longer capped at ten minutes.
        let idle = Idle::sample_with(10_000_000, 3_600_000, 0, 1800, never.limit);
        assert_eq!(idle.since_ms, None);
        assert!(idle.afk);
        let quarter = Idle::sample_with(10_000_000, 900_000, 0, 1800, never.limit);
        assert!(!quarter.afk);
        assert!(Idle::sample(10_000_000, 900_000, 0, 1800).afk);
        let two = on(|state| {
            state.set_value(ID, "idleTimeout", &json!(2));
        })
        .unwrap();
        assert_eq!(two.limit.idle_after_ms, Some(120_000));
    }

    #[test]
    fn coming_back_stays_idle_while_remain_in_idle_is_on() {
        let idle = Idle {
            since_ms: Some(5),
            afk: true,
        };
        let active = Idle::default();
        let remain = on(|_| {});
        assert_eq!(held(remain, idle, active), Some(idle));
        assert_eq!(held(remain, active, active), None);
        assert_eq!(held(remain, idle, idle), None);
        let leave = on(|state| {
            state.set_value(ID, "remainInIdle", &json!(false));
        });
        assert_eq!(held(leave, idle, active), None);
        assert_eq!(held(None, idle, active), None);
    }
}
