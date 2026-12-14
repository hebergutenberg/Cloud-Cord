//! ShowRolesInChat (`src/equicordplugins/showRolesInChat`, GPL-3.0-or-later):
//! resolves the highest visible role of a guild member for chat message headers.

use dc_state::{Guild, Id};
use std::collections::HashSet;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ChatRole {
    pub id: Id,
    pub name: String,
    pub color: u32,
}

/// Returns the member's highest non-excluded role in `guild`, excluding `@everyone` (`guild.id`).
pub(crate) fn highest_role(
    guild: &Guild,
    member_roles: &[Id],
    excluded: &HashSet<Id>,
) -> Option<ChatRole> {
    member_roles
        .iter()
        .copied()
        .filter(|&role_id| role_id != guild.id && !excluded.contains(&role_id))
        .filter_map(|role_id| {
            let name = guild.roles.get(&role_id)?.clone();
            let info = guild.role_info.get(&role_id);
            let pos = info.map_or(0, |r| r.position);
            let color = info.map_or(0, |r| r.color);
            Some((pos, role_id, name, color))
        })
        .max_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)))
        .map(|(_, id, name, color)| ChatRole { id, name, color })
}

/// Returns all excluded roles currently held by `member_roles` in descending position order.
pub(crate) fn hidden_roles_of(
    guild: &Guild,
    member_roles: &[Id],
    excluded: &HashSet<Id>,
) -> Vec<(Id, String)> {
    let mut roles: Vec<(i64, Id, String)> = member_roles
        .iter()
        .copied()
        .filter(|id| *id != guild.id && excluded.contains(id))
        .filter_map(|id| {
            let name = guild.roles.get(&id)?.clone();
            let pos = guild.role_info.get(&id).map_or(0, |r| r.position);
            Some((pos, id, name))
        })
        .collect();
    roles.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    roles.into_iter().map(|(_, id, name)| (id, name)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use dc_state::RoleInfo;

    #[test]
    fn resolves_highest_unexcluded_role_by_position() {
        let mut guild = Guild {
            id: 1,
            ..Default::default()
        };
        guild.roles.insert(1, "@everyone".into());
        guild.roles.insert(10, "Member".into());
        guild.role_info.insert(
            10,
            RoleInfo {
                position: 1,
                color: 0x00ff00,
                ..RoleInfo::default()
            },
        );
        guild.roles.insert(20, "Mod".into());
        guild.role_info.insert(
            20,
            RoleInfo {
                position: 5,
                color: 0x5865f2,
                ..RoleInfo::default()
            },
        );

        let member = vec![1, 10, 20];
        let mut excluded = HashSet::new();
        assert_eq!(
            highest_role(&guild, &member, &excluded).map(|r| r.id),
            Some(20)
        );
        excluded.insert(20);
        assert_eq!(
            highest_role(&guild, &member, &excluded).map(|r| r.id),
            Some(10)
        );
        assert_eq!(
            hidden_roles_of(&guild, &member, &excluded),
            vec![(20, "Mod".into())]
        );
    }
}
