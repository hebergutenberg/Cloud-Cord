//! MutualGroupDMs (Vencord `src/plugins/mutualGroupDMs`, GPL-3.0-or-later):
//! adds mutual group DMs to DM sidebars and a Mutual Groups tab in full profiles.

use crate::plugins::State;
use dc_state::{Id, PrivateChannel, Stores};

const ID: &str = "MutualGroupDMs";

fn on_in(state: &State) -> bool {
    state.is_on(ID)
}

pub(in crate::ui) fn on() -> bool {
    !crate::plugins::bypassed() && crate::plugins::with(on_in)
}

/// Returns group DMs (`kind == 3`) shared with `user`, newest active first.
pub(in crate::ui) fn mutual_groups(stores: &Stores, user: Id) -> Vec<PrivateChannel> {
    if !on() {
        return Vec::new();
    }
    crate::plugins::note(ID);
    mutual_groups_in(stores, user)
}

pub(super) fn mutual_groups_in(stores: &Stores, user: Id) -> Vec<PrivateChannel> {
    let mut groups: Vec<PrivateChannel> = stores
        .private_channels
        .iter()
        .filter(|dm| dm.kind == 3 && dm.recipients.contains(&user))
        .cloned()
        .collect();
    groups.sort_by_key(|left| std::cmp::Reverse(left.last_message_id));
    groups
}

/// Display name for a mutual group DM: explicit group name or comma-joined member names.
pub(in crate::ui) fn group_label(stores: &Stores, channel: &PrivateChannel) -> String {
    if let Some(name) = channel
        .name
        .as_deref()
        .filter(|name| !name.trim().is_empty())
    {
        return name.to_owned();
    }
    let me = stores.current_user.as_ref().map(|u| u.id);
    let names: Vec<String> = channel
        .recipients
        .iter()
        .filter(|id| Some(**id) != me)
        .map(|id| {
            stores.users.get(id).map_or_else(
                || id.to_string(),
                |u| {
                    u.global_name
                        .as_deref()
                        .filter(|n| !n.is_empty())
                        .unwrap_or(u.username.as_str())
                        .to_owned()
                },
            )
        })
        .collect();
    if names.is_empty() {
        "Unnamed".to_owned()
    } else {
        names.join(", ")
    }
}

/// Label for the mutual count pill / full-profile tab.
pub(in crate::ui) fn count_label(count: usize) -> String {
    match count {
        0 => "No Mutual Groups".to_owned(),
        1 => "1 Mutual Group".to_owned(),
        _ => format!("{count} Mutual Groups"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dc_state::User;

    #[test]
    fn finds_group_dms_containing_user_and_formats_fallback_name() {
        let mut stores = Stores::default();
        stores.users.insert(
            2,
            User {
                id: 2,
                username: "bob".to_owned(),
                global_name: Some("Bob".to_owned()),
                ..User::default()
            },
        );
        stores.users.insert(
            3,
            User {
                id: 3,
                username: "carol".to_owned(),
                ..User::default()
            },
        );
        stores.private_channels.push(PrivateChannel {
            id: 10,
            kind: 1,
            recipients: vec![2],
            last_message_id: 50,
            name: None,
            icon: None,
            application_id: None,
            owner_id: None,
            flags: 0,
            message_request: false,
            spam: false,
            request_timestamp: None,
            blocked_user_warning_dismissed: false,
        });
        stores.private_channels.push(PrivateChannel {
            id: 20,
            kind: 3,
            recipients: vec![2, 3],
            last_message_id: 100,
            name: None,
            icon: None,
            application_id: None,
            owner_id: None,
            flags: 0,
            message_request: false,
            spam: false,
            request_timestamp: None,
            blocked_user_warning_dismissed: false,
        });
        let found = mutual_groups_in(&stores, 2);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].id, 20);
        assert_eq!(group_label(&stores, &found[0]), "Bob, carol");
        assert_eq!(count_label(1), "1 Mutual Group");
    }
}
