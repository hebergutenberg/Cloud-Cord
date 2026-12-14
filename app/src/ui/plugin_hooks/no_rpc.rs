//! NoRPC (`src/equicordplugins/noRPC.discordDesktop`, GPL-3.0-or-later):
//! disables Discord's local RPC pipe server.

use crate::plugins::State;

const ID: &str = "NoRPC";

pub(super) fn is_enabled_in(state: &State) -> bool {
    state.is_on(ID)
}

/// True when the local RPC server must not start.
pub(crate) fn disabled() -> bool {
    !crate::plugins::bypassed() && crate::plugins::with(is_enabled_in)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_state_leaves_rpc_server_enabled() {
        let mut state = State::default();
        assert!(!is_enabled_in(&state));
        state.set_enabled(ID, true);
        assert!(is_enabled_in(&state));
    }
}
