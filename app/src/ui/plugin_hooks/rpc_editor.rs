//! RPCEditor (`src/equicordplugins/rpcEditor/index.tsx`, GPL-3.0-or-later):
//! rewrites outgoing Rich Presence / game activities according to `replacedAppIds` rules.

use crate::plugins::State;
use crate::plugins::rpc_editor::{ReplaceRule, parse_rules, transform_activities};
use serde_json::Value;

const ID: &str = "RPCEditor";

fn read_rules(state: &State) -> Vec<ReplaceRule> {
    if !state.is_on(ID) {
        return Vec::new();
    }
    let raw = state.value(ID, "replacedAppIds");
    parse_rules(&raw)
}

pub(in crate::ui) fn transform(activities: Vec<Value>) -> Vec<Value> {
    if crate::plugins::bypassed() {
        return activities;
    }
    let rules = crate::plugins::with(read_rules);
    transform_activities(activities, &rules)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn off_state_and_rule_loading_follow_rpc_editor() {
        let mut state = State::default();
        assert!(read_rules(&state).is_empty());
        state.set_enabled(ID, true);
        state.set_value(
            ID,
            "replacedAppIds",
            &json!([{"appId": "111", "enabled": true, "newName": "Renamed"}]),
        );
        let rules = read_rules(&state);
        assert_eq!(rules.len(), 1);
        let out = transform_activities(
            vec![json!({"application_id": "111", "name": "Orig"})],
            &rules,
        );
        assert_eq!(out[0]["name"], "Renamed");
    }
}
