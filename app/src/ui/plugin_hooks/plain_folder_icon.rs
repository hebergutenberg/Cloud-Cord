//! PlainFolderIcon UI hook (`src/plugins/plainFolderIcon`):
//! shows the plain folder icon instead of the 2x2 mini server tiles on closed folders in the server rail.

use crate::plugins::State;

const ID: &str = "PlainFolderIcon";

fn on_in(state: &State) -> bool {
    state.is_on(ID)
}

pub(in crate::ui) fn is_enabled() -> bool {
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
