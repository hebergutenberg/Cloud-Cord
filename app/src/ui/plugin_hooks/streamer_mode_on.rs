//! StreamerModeOn (`src/plugins/streamerModeOnStream`, GPL-3.0-or-later):
//! enables streamer mode while you are streaming via Go Live and disables it when your stream ends.

use super::super::Root;
use crate::plugins::State;

const ID: &str = "StreamerModeOn";

pub(super) fn is_enabled_in(state: &State) -> bool {
    state.is_on(ID)
}

pub(in crate::ui) fn is_enabled() -> bool {
    !crate::plugins::bypassed() && crate::plugins::with(is_enabled_in)
}

impl Root {
    /// Toggles `streaming_enable_streamer_mode` when your own Go Live stream starts or stops.
    pub(in crate::ui) fn streamer_mode_on_stream(&self, active: bool) {
        if !is_enabled() {
            return;
        }
        let me = self.stores.current_user.as_ref().map(|user| user.id);
        crate::notifications::set_switch("streaming_enable_streamer_mode", active, me);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_state_leaves_streamer_mode_untouched() {
        let mut state = State::default();
        assert!(!is_enabled_in(&state));
        state.set_enabled(ID, true);
        assert!(is_enabled_in(&state));
    }
}
