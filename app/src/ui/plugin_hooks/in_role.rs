//! InRole (`src/equicordplugins/inRole`, GPL-3.0-or-later):
//! lists loaded guild members belonging to a role from the role context menu, message role mentions, or `/inrole`.

use super::super::context_menu::{Act, Entry, Row, Target};
use super::super::{Root, avatar_source, color, icon, modal};
use crate::plugins::State;
use dc_state::Id;
use gpui::{AnyElement, Context, FontWeight, IntoElement, SharedString, div, img, prelude::*, px};
use std::sync::{Mutex, OnceLock};

const ID: &str = "InRole";

#[derive(Clone, Debug)]
struct DialogState {
    guild_id: Id,
    role_id: Id,
    members: Vec<Id>,
}

static DIALOG: OnceLock<Mutex<Option<DialogState>>> = OnceLock::new();

fn dialog_slot() -> &'static Mutex<Option<DialogState>> {
    DIALOG.get_or_init(|| Mutex::new(None))
}

pub(super) fn is_enabled_in(state: &State) -> bool {
    state.is_on(ID)
}

pub(in crate::ui) fn is_enabled() -> bool {
    !crate::plugins::bypassed() && crate::plugins::with(is_enabled_in)
}

pub(in crate::ui) fn close() -> bool {
    let Ok(mut slot) = dialog_slot().lock() else {
        return false;
    };
    slot.take().is_some()
}

pub(in crate::ui) fn members_in_role(
    stores: &dc_state::Stores,
    guild_id: Id,
    role_id: Id,
) -> Vec<Id> {
    let mut ids: Vec<Id> = stores
        .members
        .of(guild_id)
        .iter()
        .filter(|member| member.roles.contains(&role_id))
        .map(|member| member.user.id)
        .collect();
    ids.sort_unstable();
    ids.dedup();
    ids
}

/// Extracts `<@&id>` role mentions present in `content`.
pub(in crate::ui) fn role_mentions_in(content: &str) -> Vec<Id> {
    let mut out = Vec::new();
    let mut rest = content;
    while let Some(pos) = rest.find("<@&") {
        let after = &rest[pos + 3..];
        if let Some(end) = after.find('>') {
            if let Ok(id) = after[..end].parse::<Id>()
                && !out.contains(&id)
            {
                out.push(id);
            }
            rest = &after[end + 1..];
        } else {
            break;
        }
    }
    out
}

impl Root {
    /// Adds "View Members in Role" to role, permission-role, and profile role-chip menus.
    pub(in crate::ui) fn with_in_role_row(
        &self,
        mut items: Vec<Entry>,
        target: Target,
    ) -> Vec<Entry> {
        if !is_enabled() {
            return items;
        }
        let show = matches!(
            target,
            Target::Role { .. } | Target::PluginPermissionRole { .. }
        ) || (matches!(target, Target::RoleChip(_)) && self.guild.is_some());
        if show {
            items.push(Entry::Row(
                Row::new(Act::PluginInRole, "View Members in Role").icon("plugin_role_members"),
            ));
        }
        items
    }

    pub(in crate::ui) fn open_in_role_modal(
        &mut self,
        guild_id: Id,
        role_id: Id,
        cx: &mut Context<Self>,
    ) {
        if !is_enabled() {
            return;
        }
        let members = members_in_role(&self.stores, guild_id, role_id);
        if let Ok(mut slot) = dialog_slot().lock() {
            *slot = Some(DialogState {
                guild_id,
                role_id,
                members,
            });
        }
        cx.notify();
    }

    pub(in crate::ui) fn in_role_modal(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let current = dialog_slot().lock().ok()?.clone()?;
        let guild = self.stores.guild(current.guild_id);
        let role_name = guild
            .and_then(|g| g.roles.get(&current.role_id))
            .cloned()
            .unwrap_or_else(|| "Unknown Role".to_owned());
        let role_color = guild
            .and_then(|g| g.role_info.get(&current.role_id))
            .map_or(0, |info| info.color);
        let dot_color = if role_color == 0 {
            color("--interactive-icon-default")
        } else {
            gpui::rgb(role_color)
        };

        let header = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(div().size(px(12.)).rounded_full().bg(dot_color))
            .child(
                div()
                    .text_size(px(15.))
                    .font_weight(FontWeight(600.))
                    .text_color(color("--text-strong"))
                    .child(role_name),
            )
            .child(
                div()
                    .text_size(px(13.))
                    .text_color(color("--text-muted"))
                    .child(format!("({} loaded)", current.members.len())),
            );

        let list = if current.members.is_empty() {
            div()
                .py(px(24.))
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(14.))
                .text_color(color("--text-muted"))
                .child("No loaded members hold this role.")
                .into_any_element()
        } else {
            div()
                .id("in-role-members-list")
                .max_h(px(360.))
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap(px(4.))
                .children(current.members.iter().enumerate().map(|(ix, &uid)| {
                    let user = self.stores.users.get(&uid).cloned().unwrap_or_default();
                    let nick = self
                        .stores
                        .members
                        .get(current.guild_id, uid)
                        .and_then(|m| m.nick.as_deref())
                        .unwrap_or_else(|| user.display_name())
                        .to_owned();
                    let (av_key, av_url) = avatar_source(&user);
                    let avatar = self.images.get(&av_key).cloned();
                    if avatar.is_none() {
                        self.want_image(av_key, av_url, cx);
                    }
                    div()
                        .id(SharedString::from(format!("in-role-member-{ix}")))
                        .px(px(8.))
                        .py(px(6.))
                        .rounded(px(6.))
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .cursor_pointer()
                        .hover(|s| s.bg(color("--background-mod-subtle")))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            close();
                            this.open_full_profile(uid, window, cx);
                        }))
                        .child(match avatar {
                            Some(image) => {
                                img(image).size(px(28.)).rounded_full().into_any_element()
                            }
                            None => div()
                                .size(px(28.))
                                .rounded_full()
                                .bg(color("--background-surface-higher"))
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(icon("role_person", 16., "--text-muted"))
                                .into_any_element(),
                        })
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.))
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(px(14.))
                                        .font_weight(FontWeight(500.))
                                        .text_color(color("--text-default"))
                                        .child(nick),
                                )
                                .child(
                                    div()
                                        .text_size(px(12.))
                                        .text_color(color("--text-muted"))
                                        .child(format!("@{}", user.username)),
                                ),
                        )
                }))
                .into_any_element()
        };

        let body = div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(header)
            .child(list)
            .into_any_element();

        Some(modal::render(
            modal::Spec {
                id: "plugin-in-role-modal",
                title: "Members in Role".into(),
                subtitle: None,
                body: Some(body),
                buttons: vec![modal::button(
                    "in-role-close",
                    "Close",
                    modal::Tone::Secondary,
                    |_, _, cx| {
                        close();
                        cx.notify();
                    },
                )],
                close: Box::new(|_, _, cx| {
                    close();
                    cx.notify();
                }),
            },
            cx,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_state_and_role_mention_parsing_follow_in_role() {
        let mut state = State::default();
        assert!(!is_enabled_in(&state));
        state.set_enabled(ID, true);
        assert!(is_enabled_in(&state));

        assert_eq!(
            role_mentions_in("hi <@&12345> and <@&67890> <@&12345>"),
            vec![12345, 67890]
        );
        assert!(role_mentions_in("no roles <@999>").is_empty());
    }
}
