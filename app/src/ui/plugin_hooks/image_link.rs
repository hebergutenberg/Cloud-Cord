//! ImageLink (Vencord `src/plugins/imageLink`, GPL-3.0-or-later):
//! keeps image and GIF URLs visible in message content even when they are the only content.

use crate::plugins::State;

const ID: &str = "ImageLink";

pub(super) fn keeps_in(state: &State) -> bool {
    state.is_on(ID)
}

/// Returns `true` when `ImageLink` is enabled so inline-media links are not hidden.
pub(in crate::ui) fn image_link_keeps_url() -> bool {
    if crate::plugins::bypassed() {
        return false;
    }
    let keep = crate::plugins::with(keeps_in);
    if keep {
        crate::plugins::note(ID);
    }
    keep
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_state_keeps_default_inline_link_hiding() {
        assert!(!keeps_in(&State::default()));
        let mut state = State::default();
        state.set_enabled(ID, true);
        assert!(keeps_in(&state));
    }
}
