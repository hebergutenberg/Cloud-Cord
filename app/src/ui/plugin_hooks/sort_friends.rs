//! SortFriends (`src/plugins/sortFriendRequests`, GPL-3.0-or-later):
//! sorts pending friend requests by descending timestamp and optionally displays dates.

use crate::plugins::State;
use crate::plugins::sort_friends::{format_request_date, sort_pending};
use dc_state::User;
use serde_json::Value;
use std::collections::HashMap;

const ID: &str = "SortFriends";

pub(super) fn read_in(state: &State) -> Option<bool> {
    state
        .is_on(ID)
        .then(|| state.value(ID, "showDates") == Value::Bool(true))
}

pub(in crate::ui) fn maybe_sort_pending(
    list: &mut [(User, u64)],
    since_by_user: &HashMap<dc_state::Id, String>,
    incoming_kind: u64,
) {
    if !crate::plugins::bypassed() && crate::plugins::with(read_in).is_some() {
        sort_pending(list, since_by_user, incoming_kind);
    }
}

pub(in crate::ui) fn date_suffix(since: Option<&str>) -> Option<String> {
    if crate::plugins::bypassed() || crate::plugins::with(read_in) != Some(true) {
        return None;
    }
    format_request_date(since?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_state_keeps_stock_sorting_and_subtitles() {
        assert_eq!(read_in(&State::default()), None);
        let mut state = State::default();
        state.set_enabled(ID, true);
        assert_eq!(read_in(&state), Some(false));
        state.set_value(ID, "showDates", &Value::Bool(true));
        assert_eq!(read_in(&state), Some(true));
    }
}
