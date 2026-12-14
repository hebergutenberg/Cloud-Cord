//! ShowAllMessageButtons (Vencord `src/plugins/showAllMessageButtons`, GPL-3.0-or-later): the message hover bar is
//! always the one Shift shows. Not part of the pinned client.
//!
//! The patch drops `shiftKey&&` from `isExpanded`, so the bar is expanded whenever no picker or menu of it is open and
//! keyboard mode is off. `noShiftDelete` and `noShiftPin` make the expanded bar's Delete and Pin act at once, as a
//! Shift click does (`deleteMessage`, `pinMessage`/`unpinMessage`), and `noQuickReacts` off keeps the quick reactions
//! that the expanded bar drops.

use crate::plugins::State;
use serde_json::Value;

const ID: &str = "ShowAllMessageButtons";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::ui) struct Settings {
    pub no_shift_delete: bool,
    pub no_shift_pin: bool,
    pub quick_reacts: bool,
}

impl Settings {
    pub(super) fn read(state: &State) -> Option<Self> {
        if !state.is_on(ID) {
            return None;
        }
        let flag = |key| state.value(ID, key) == Value::Bool(true);
        Some(Self {
            no_shift_delete: flag("noShiftDelete"),
            no_shift_pin: flag("noShiftPin"),
            quick_reacts: !flag("noQuickReacts"),
        })
    }
}

/// The plugin's settings, or `None` while it is off.
pub(in crate::ui) fn show_all_message_buttons() -> Option<Settings> {
    if crate::plugins::bypassed() {
        return None;
    }
    crate::plugins::with(Settings::read)
}

/// `isExpanded`: Shift held (or the plugin on), not in keyboard mode, and no picker or menu of the bar open.
pub(in crate::ui) fn expanded(plugin: Option<Settings>, shift: bool, others: bool) -> bool {
    (shift || plugin.is_some()) && others
}

/// A click on the expanded bar's Delete (`pin` false) or Pin asks nothing: Shift held, or the plugin's setting.
pub(in crate::ui) fn unconfirmed(plugin: Option<Settings>, pin: bool, shift: bool) -> bool {
    shift
        || plugin.is_some_and(|settings| {
            if pin {
                settings.no_shift_pin
            } else {
                settings.no_shift_delete
            }
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_bar_is_expanded_and_its_buttons_ask_nothing() {
        assert!(Settings::read(&State::default()).is_none());
        let mut state = State::default();
        state.set_enabled(ID, true);
        let on = Settings::read(&state);
        assert_eq!(
            on,
            Some(Settings {
                no_shift_delete: true,
                no_shift_pin: true,
                quick_reacts: false,
            })
        );
        assert!(expanded(on, false, true));
        assert!(!expanded(on, false, false));
        assert!(!expanded(None, false, true));
        assert!(expanded(None, true, true));
        assert!(unconfirmed(on, true, false) && unconfirmed(on, false, false));
        assert!(!unconfirmed(None, true, false));
        assert!(unconfirmed(None, false, true));
        state.set_value(ID, "noShiftPin", &json!(false));
        state.set_value(ID, "noQuickReacts", &json!(false));
        let some = Settings::read(&state);
        assert!(!unconfirmed(some, true, false));
        assert!(unconfirmed(some, false, false));
        assert!(some.unwrap().quick_reacts);
    }
}
