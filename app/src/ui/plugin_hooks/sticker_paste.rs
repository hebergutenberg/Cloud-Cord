//! StickerPaste UI hook (`src/plugins/stickerPaste`):
//! clicking a sticker in the picker stages it into the composer instead of sending immediately.

use crate::plugins::State;

const ID: &str = "StickerPaste";

fn on_in(state: &State) -> bool {
    state.is_on(ID)
}

pub(in crate::ui) fn should_stage_only() -> bool {
    !crate::plugins::bypassed() && crate::plugins::with(on_in)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_by_default() {
        let mut state = State::default();
        assert!(!on_in(&state));
        state.set_enabled(ID, true);
        assert!(on_in(&state));
    }
}
