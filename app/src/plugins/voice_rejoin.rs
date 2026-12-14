//! VoiceRejoin (`src/equicordplugins/voiceRejoin`, GPL-3.0-or-later):
//! pure reconnect decision logic for rejoining a voice call across gateway restarts.

use dc_state::Id;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct SavedVoiceState {
    pub guild_id: Option<Id>,
    pub channel_id: Id,
    pub timestamp_ms: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ReconnectDecision {
    Rejoin { guild_id: Id, channel_id: Id },
    ClearSession,
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn evaluate_rejoin(
    saved: Option<&SavedVoiceState>,
    was_in_vc: bool,
    now_ms: i64,
    timeout_secs: u64,
    apply_only_to_dms: bool,
    prevent_mode: &str,
    is_dm: bool,
    others_in_call: usize,
    already_in_voice: bool,
) -> ReconnectDecision {
    if !was_in_vc || already_in_voice {
        return ReconnectDecision::ClearSession;
    }
    let Some(saved) = saved else {
        return ReconnectDecision::ClearSession;
    };
    let timeout_ms = (timeout_secs as i64).saturating_mul(1000);
    if now_ms.saturating_sub(saved.timestamp_ms) > timeout_ms {
        return ReconnectDecision::ClearSession;
    }
    if apply_only_to_dms && !is_dm {
        return ReconnectDecision::ClearSession;
    }
    let check_empty = match prevent_mode {
        "none" => false,
        "dms" => is_dm,
        "servers" => !is_dm,
        _ => true,
    };
    if check_empty && others_in_call == 0 {
        return ReconnectDecision::ClearSession;
    }
    ReconnectDecision::Rejoin {
        guild_id: saved.guild_id.unwrap_or(0),
        channel_id: saved.channel_id,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evaluates_rejoin_timeout_dm_filter_and_empty_call_rules() {
        let saved = SavedVoiceState {
            guild_id: Some(7),
            channel_id: 70,
            timestamp_ms: 100_000,
        };
        assert_eq!(
            evaluate_rejoin(
                Some(&saved),
                false,
                105_000,
                30,
                false,
                "both",
                false,
                1,
                false
            ),
            ReconnectDecision::ClearSession
        );
        assert_eq!(
            evaluate_rejoin(
                Some(&saved),
                true,
                131_000,
                30,
                false,
                "both",
                false,
                1,
                false
            ),
            ReconnectDecision::ClearSession
        );
        assert_eq!(
            evaluate_rejoin(
                Some(&saved),
                true,
                105_000,
                30,
                true,
                "both",
                false,
                1,
                false
            ),
            ReconnectDecision::ClearSession
        );
        assert_eq!(
            evaluate_rejoin(
                Some(&saved),
                true,
                105_000,
                30,
                false,
                "both",
                false,
                0,
                false
            ),
            ReconnectDecision::ClearSession
        );
        assert_eq!(
            evaluate_rejoin(
                Some(&saved),
                true,
                105_000,
                30,
                false,
                "both",
                false,
                2,
                false
            ),
            ReconnectDecision::Rejoin {
                guild_id: 7,
                channel_id: 70
            }
        );
    }
}
