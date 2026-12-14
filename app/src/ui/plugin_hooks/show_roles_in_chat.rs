//! ShowRolesInChat (`src/equicordplugins/showRolesInChat`, GPL-3.0-or-later):
//! renders a member's highest unexcluded role beside their author name in messages and persists excluded roles.

use super::super::Root;
use super::super::color;
use super::super::context_menu::{Act, Entry, Row, SubRow, Target};
use super::super::tooltip::{Body, Side, Tip};
use crate::plugins::State;
use crate::plugins::show_roles_in_chat::{ChatRole, hidden_roles_of, highest_role};
use dc_state::Id;
use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString,
    Styled, div, px, rgb, svg,
};
use serde_json::Value;
use std::cell::RefCell;
use std::collections::HashSet;

const ID: &str = "ShowRolesInChat";
const STORAGE_KEY: &str = "plugin-show-roles-in-chat-excluded";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Settings {
    pub show_bots: bool,
    pub use_role_color: bool,
}

thread_local! {
    static EXCLUDED: RefCell<Option<HashSet<Id>>> = const { RefCell::new(None) };
}

fn load_excluded() -> HashSet<Id> {
    if cfg!(test) {
        return HashSet::new();
    }
    crate::storage::get(STORAGE_KEY)
        .and_then(|v| v.as_array().cloned())
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_str().and_then(|s| s.parse::<Id>().ok()))
        .collect()
}

fn save_excluded(set: &HashSet<Id>) {
    if cfg!(test) {
        return;
    }
    let mut ids: Vec<Id> = set.iter().copied().collect();
    ids.sort_unstable();
    let arr: Vec<Value> = ids
        .into_iter()
        .map(|id| Value::from(id.to_string()))
        .collect();
    crate::storage::set(STORAGE_KEY, Value::Array(arr));
}

pub(in crate::ui) fn with_excluded<R>(f: impl FnOnce(&mut HashSet<Id>) -> R) -> R {
    EXCLUDED.with(|cell| {
        let mut borrow = cell.borrow_mut();
        let set = borrow.get_or_insert_with(load_excluded);
        f(set)
    })
}

pub(in crate::ui) fn is_role_excluded(role_id: Id) -> bool {
    with_excluded(|set| set.contains(&role_id))
}

pub(in crate::ui) fn toggle_excluded_role(role_id: Id) {
    with_excluded(|set| {
        if !set.remove(&role_id) {
            set.insert(role_id);
        }
        save_excluded(set);
    });
}

pub(super) fn read_in(state: &State) -> Option<Settings> {
    if !state.is_on(ID) {
        return None;
    }
    let flag = |k| state.value(ID, k) == Value::Bool(true);
    Some(Settings {
        show_bots: flag("showBots"),
        use_role_color: flag("useRoleColor"),
    })
}

pub(in crate::ui) fn is_enabled() -> bool {
    !crate::plugins::bypassed() && crate::plugins::with(|state| state.is_on(ID))
}

impl Root {
    pub(in crate::ui) fn show_roles_in_chat_badge(
        &self,
        author: &dc_state::User,
        message_id: Id,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if crate::plugins::bypassed() {
            return None;
        }
        let settings = crate::plugins::with(read_in)?;
        if author.bot && !settings.show_bots {
            return None;
        }
        let guild = self.current_guild()?;
        let member = self.stores.members.get(guild.id, author.id)?;
        let ChatRole {
            id: role_id,
            name: role_name,
            color: role_color,
        } = with_excluded(|excluded| highest_role(guild, &member.roles, excluded))?;
        let guild_id = guild.id;
        let user_id = author.id;
        let tint = if settings.use_role_color && role_color != 0 {
            gpui::Hsla::from(rgb(role_color))
        } else {
            gpui::Hsla::from(color("--text-default"))
        };
        let badge = div()
            .id(SharedString::from(format!(
                "chat-highest-role-{message_id}"
            )))
            .ml(px(5.))
            .mt(px(2.))
            .h(px(16.))
            .px(px(4.))
            .rounded(px(4.))
            .bg(color("--background-mod-subtle"))
            .flex()
            .flex_none()
            .items_center()
            .gap(px(3.))
            .cursor_pointer()
            .on_mouse_down(
                gpui::MouseButton::Right,
                cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.open_context_menu(
                        Target::PluginChatRole {
                            guild: guild_id,
                            role: role_id,
                            user: user_id,
                        },
                        ev.position,
                        cx,
                    );
                }),
            )
            .child(
                svg()
                    .path("icons/role_shield.svg")
                    .size(px(12.))
                    .text_color(tint),
            )
            .child(
                div()
                    .max_w(px(100.))
                    .truncate()
                    .text_size(px(11.))
                    .line_height(px(14.))
                    .font_weight(FontWeight(600.))
                    .text_color(color("--text-default"))
                    .child(role_name.clone()),
            );
        Some(
            self.with_tip(
                format!("chat-highest-role-tip-{message_id}"),
                Tip::body(Body::Text(role_name.into()), Side::Top),
                badge,
                cx,
            )
            .into_any_element(),
        )
    }

    pub(in crate::ui) fn with_chat_role_row(
        &self,
        mut items: Vec<Entry>,
        target: Target,
    ) -> Vec<Entry> {
        if !is_enabled() {
            return items;
        }
        let role_id = match target {
            Target::Role { role, .. } | Target::RoleChip(role) => role,
            _ => return items,
        };
        let label = if is_role_excluded(role_id) {
            "Show Role in Chat"
        } else {
            "Hide Role in Chat"
        };
        items.push(Entry::Separator);
        items.push(Entry::Row(Row::new(Act::PluginToggleChatRole, label)));
        items
    }

    pub(in crate::ui) fn show_roles_in_chat_items(
        &self,
        guild_id: Id,
        role_id: Id,
        user_id: Id,
    ) -> Vec<Entry> {
        let excluded_now = is_role_excluded(role_id);
        let mut out = vec![Entry::Row(Row::new(
            Act::PluginToggleChatRole,
            if excluded_now {
                "Show Role in Chat"
            } else {
                "Hide Role in Chat"
            },
        ))];
        if !self.show_roles_hidden_list(guild_id, user_id).is_empty() {
            out.push(Entry::Row(
                Row::new(Act::PluginUnhideChatRoles, "Unhide Roles in Chat").caret(),
            ));
        }
        out
    }

    pub(in crate::ui) fn show_roles_hidden_list(
        &self,
        guild_id: Id,
        user_id: Id,
    ) -> Vec<(Id, String)> {
        let Some(guild) = self.stores.guild(guild_id) else {
            return Vec::new();
        };
        let Some(member) = self.stores.members.get(guild_id, user_id) else {
            return Vec::new();
        };
        with_excluded(|excluded| hidden_roles_of(guild, &member.roles, excluded))
    }

    pub(in crate::ui) fn show_roles_unhide_sub_rows(
        &self,
        guild_id: Id,
        user_id: Id,
    ) -> Vec<SubRow> {
        self.show_roles_hidden_list(guild_id, user_id)
            .into_iter()
            .map(|(id, name)| SubRow {
                label: name,
                id,
                ..SubRow::default()
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_state_and_settings_follow_show_roles_in_chat() {
        assert_eq!(read_in(&State::default()), None);
        let mut state = State::default();
        state.set_enabled(ID, true);
        assert_eq!(
            read_in(&state),
            Some(Settings {
                show_bots: false,
                use_role_color: true,
            })
        );
        state.set_value(ID, "showBots", &Value::Bool(true));
        state.set_value(ID, "useRoleColor", &Value::Bool(false));
        assert_eq!(
            read_in(&state),
            Some(Settings {
                show_bots: true,
                use_role_color: false,
            })
        );
    }
}
