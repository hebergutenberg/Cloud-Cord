//! UniversalMention UI hook (`src/equicordplugins/universalMention`):
//! broadens `@mention` autocomplete candidates beyond current channel access / current server.

use crate::plugins::State;
use dc_state::{Id, PrivateChannel, User};
use std::collections::HashSet;

const ID: &str = "UniversalMention";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::ui) struct MentionScope {
    pub bypass_channel_access: bool,
    pub include_cached_users: bool,
    pub only_dm_users: bool,
}

fn scope_in(state: &State) -> MentionScope {
    if !state.is_on(ID) {
        return MentionScope::default();
    }
    let global = state.value(ID, "globalMention");
    let only_dm = state.value(ID, "onlyDMUsers");
    let global_on = global.as_bool().unwrap_or(false);
    let only_dm_on = only_dm.as_bool().unwrap_or(false);
    MentionScope {
        bypass_channel_access: true,
        include_cached_users: global_on || only_dm_on,
        only_dm_users: only_dm_on,
    }
}

pub(in crate::ui) fn scope() -> MentionScope {
    if crate::plugins::bypassed() {
        return MentionScope::default();
    }
    crate::plugins::with(scope_in)
}

/// Appends cached users to `out` (deduplicating IDs), honoring `only_dm_users`.
pub(in crate::ui) fn append_extra_users(
    out: &mut Vec<(User, Option<String>)>,
    users: &dc_state::users::Users,
    private_channels: &[PrivateChannel],
    scope: MentionScope,
) {
    if !scope.include_cached_users {
        return;
    }
    let mut seen: HashSet<Id> = out.iter().map(|(u, _)| u.id).collect();
    let dm_user_ids: Option<HashSet<Id>> = scope.only_dm_users.then(|| {
        private_channels
            .iter()
            .filter(|ch| ch.kind == 1)
            .flat_map(|ch| ch.recipients.iter().copied())
            .collect()
    });
    for user in users.values() {
        if seen.contains(&user.id) {
            continue;
        }
        if let Some(allowed) = &dm_user_ids
            && !allowed.contains(&user.id)
        {
            continue;
        }
        seen.insert(user.id);
        out.push((user.clone(), None));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::collections::HashMap;

    #[test]
    fn filters_cached_users_to_dm_recipients_when_only_dm_users_enabled() {
        let mut state = State::default();
        assert_eq!(scope_in(&state), MentionScope::default());

        state.set_enabled(ID, true);
        state.set_value(ID, "globalMention", &json!(true));
        state.set_value(ID, "onlyDMUsers", &json!(true));
        let sc = scope_in(&state);
        assert!(sc.include_cached_users && sc.only_dm_users);

        let mut users = HashMap::new();
        users.insert(
            1,
            User {
                id: 1,
                username: "dm_friend".into(),
                ..User::default()
            },
        );
        users.insert(
            2,
            User {
                id: 2,
                username: "stranger".into(),
                ..User::default()
            },
        );
        let dms = vec![PrivateChannel {
            id: 50,
            kind: 1,
            name: None,
            icon: None,
            owner_id: None,
            application_id: None,
            last_message_id: 0,
            recipients: vec![1],
            flags: 0,
            message_request: false,
            spam: false,
            request_timestamp: None,
            blocked_user_warning_dismissed: false,
        }];
        let users = dc_state::users::Users::from(users);
        let mut out = Vec::new();
        append_extra_users(&mut out, &users, &dms, sc);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].0.id, 1);
    }
}
