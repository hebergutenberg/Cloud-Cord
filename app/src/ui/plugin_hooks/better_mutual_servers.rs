//! BetterMutualServers (`src/equicordplugins/betterMutualServers/index.tsx`): renders join dates
//! and up to two role chips (with a `+N` hidden roles tooltip) inside mutual server rows.

use super::super::Root;
use super::super::tooltip::{Side, Tip};
use crate::net::Request;
use crate::plugins::{self, State};
use dc_state::members::Member;
use dc_state::{Guild, Id};
use gpui::{
    AnyElement, Context, FontWeight, Hsla, IntoElement, SharedString, div, prelude::*, px, rgb,
};

const ID: &str = "BetterMutualServers";
const MAX_ROLES: usize = 2;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::ui) struct MutualDetails {
    pub joined: Option<String>,
    pub roles: Vec<(String, u32)>,
    pub hidden_roles: Vec<String>,
}

pub(in crate::ui) fn active_in(state: &State) -> bool {
    !plugins::bypassed() && state.is_on(ID)
}

pub(in crate::ui) fn active() -> bool {
    plugins::with(active_in)
}

pub(in crate::ui) fn format_joined_date(raw: &str) -> Option<String> {
    let dt = chrono::DateTime::parse_from_rfc3339(raw)
        .ok()
        .map(|parsed| parsed.with_timezone(&chrono::Local))?;
    Some(format!("Joined {}", dt.format("%b %-d, %Y")))
}

pub(in crate::ui) fn human_friendly_join(items: &[String]) -> String {
    match items.len() {
        0 => String::new(),
        1 => items[0].clone(),
        2 => format!("{} and {}", items[0], items[1]),
        _ => {
            let last = &items[items.len() - 1];
            let head = items[..items.len() - 1].join(", ");
            format!("{head}, and {last}")
        }
    }
}

pub(in crate::ui) fn summarize_member_in(
    state: &State,
    guild: &Guild,
    member: Option<&Member>,
) -> Option<MutualDetails> {
    if !active_in(state) {
        return None;
    }
    let member = member?;
    let joined = member.joined_at.as_deref().and_then(format_joined_date);
    let mut role_ids: Vec<Id> = member
        .roles
        .iter()
        .copied()
        .filter(|id| *id != guild.id && guild.roles.contains_key(id))
        .collect();
    role_ids.sort_by_key(|id| {
        let info = guild.role_info.get(id).copied().unwrap_or_default();
        (std::cmp::Reverse(info.position), *id)
    });
    let all_roles: Vec<(String, u32)> = role_ids
        .into_iter()
        .filter_map(|id| {
            let name = guild.roles.get(&id)?.clone();
            let color = guild.role_info.get(&id).map_or(0, |info| info.color);
            Some((name, color))
        })
        .collect();
    let roles = all_roles
        .iter()
        .take(MAX_ROLES)
        .cloned()
        .collect::<Vec<_>>();
    let hidden_roles = all_roles
        .into_iter()
        .skip(MAX_ROLES)
        .map(|(name, _)| name)
        .collect::<Vec<_>>();
    if joined.is_none() && roles.is_empty() && hidden_roles.is_empty() {
        return None;
    }
    Some(MutualDetails {
        joined,
        roles,
        hidden_roles,
    })
}

impl Root {
    pub(in crate::ui) fn prefetch_mutual_server_members(&mut self, guilds: &[Id], user_id: Id) {
        if !active() {
            return;
        }
        let missing: Vec<Id> = guilds
            .iter()
            .copied()
            .filter(|gid| {
                self.stores.members.get(*gid, user_id).is_none()
                    && self.bms_requested.insert((*gid, user_id))
            })
            .collect();
        if !missing.is_empty() {
            let _ = self.requests.send(Request::GuildMembers {
                guilds: missing,
                query: String::new(),
                limit: 1,
                user_ids: vec![user_id],
            });
        }
    }

    pub(in crate::ui) fn mutual_server_details(
        &self,
        prefix: &str,
        guild_id: Id,
        user_id: Id,
        subtle: Hsla,
        default: Hsla,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !active() {
            return None;
        }
        let guild = self
            .stores
            .guilds
            .iter()
            .find(|known| known.id == guild_id)?;
        let member = self.stores.members.get(guild_id, user_id);
        let details = plugins::with(|state| summarize_member_in(state, guild, member))?;
        let mut row = div()
            .mt(px(2.))
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(4.));
        if let Some(joined) = details.joined {
            row = row.child(
                div()
                    .text_size(px(11.))
                    .line_height(px(14.))
                    .font_weight(FontWeight(500.))
                    .text_color(subtle)
                    .child(joined),
            );
        }
        for (name, tint) in details.roles {
            let dot_color: Hsla = if tint == 0 { subtle } else { rgb(tint).into() };
            row = row.child(
                div()
                    .px(px(6.))
                    .py(px(1.))
                    .rounded(px(10.))
                    .border_1()
                    .border_color(super::super::color("--border-subtle"))
                    .bg(super::super::color("--background-mod-subtle"))
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .max_w(px(120.))
                    .child(div().size(px(6.)).flex_none().rounded_full().bg(dot_color))
                    .child(
                        div()
                            .min_w(px(0.))
                            .truncate()
                            .text_size(px(11.))
                            .line_height(px(14.))
                            .font_weight(FontWeight(500.))
                            .text_color(default)
                            .child(name),
                    ),
            );
        }
        if !details.hidden_roles.is_empty() {
            let count = details.hidden_roles.len();
            let tip_text = human_friendly_join(&details.hidden_roles);
            let badge = div()
                .id(SharedString::from(format!(
                    "{prefix}-bms-more-{guild_id}-{user_id}"
                )))
                .px(px(5.))
                .py(px(1.))
                .rounded(px(10.))
                .bg(super::super::color("--background-mod-subtle"))
                .text_size(px(11.))
                .line_height(px(14.))
                .font_weight(FontWeight(500.))
                .text_color(subtle)
                .child(format!("+{count}"));
            row = row.child(self.with_tip(
                format!("{prefix}-bms-more-tip-{guild_id}-{user_id}"),
                Tip::body(
                    super::super::tooltip::Body::Text(tip_text.into()),
                    Side::Top,
                ),
                badge,
                cx,
            ));
        }
        Some(row.into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::plugin_hooks::tests::with_on;
    use dc_state::User;

    #[test]
    fn off_state_and_role_limits_follow_better_mutual_servers() {
        let mut guild = Guild {
            id: 100,
            ..Default::default()
        };
        guild.roles.insert(100, "@everyone".into());
        guild.roles.insert(101, "Alpha".into());
        guild.roles.insert(102, "Beta".into());
        guild.roles.insert(103, "Gamma".into());
        guild.role_info.insert(
            101,
            dc_state::RoleInfo {
                color: 0xff0000,
                position: 1,
                ..Default::default()
            },
        );
        guild.role_info.insert(
            102,
            dc_state::RoleInfo {
                color: 0x00ff00,
                position: 5,
                ..Default::default()
            },
        );
        guild.role_info.insert(
            103,
            dc_state::RoleInfo {
                color: 0x0000ff,
                position: 3,
                ..Default::default()
            },
        );

        let member = Member {
            user: User::default(),
            nick: None,
            avatar: None,
            avatar_decoration: None,
            roles: vec![100, 101, 102, 103],
            joined_at: Some("2024-03-15T12:00:00Z".into()),
            pending: false,
            display_name_styles: None,
            timeout_until: None,
            unusual_dm_activity_until: None,
            flags: 0,
            premium_since: None,
        };

        assert!(summarize_member_in(&State::default(), &guild, Some(&member)).is_none());
        let state = with_on(ID);
        let summary = summarize_member_in(&state, &guild, Some(&member)).unwrap();
        assert_eq!(summary.joined.as_deref(), Some("Joined Mar 15, 2024"));
        assert_eq!(
            summary.roles,
            vec![("Beta".into(), 0x00ff00), ("Gamma".into(), 0x0000ff)]
        );
        assert_eq!(summary.hidden_roles, vec!["Alpha".to_owned()]);
        assert_eq!(
            human_friendly_join(&["A".into(), "B".into(), "C".into()]),
            "A, B, and C"
        );
    }
}
