//! ImplicitRelationships (`src/plugins/implicitRelationships/index.ts`, GPL-3.0-or-later):
//! lists users you have communication affinity with (and no existing relationship) in the Friends tab.

use super::super::Root;
use super::super::color;
use crate::net::Request;
use crate::plugins::{self, State};
use dc_state::User;
use gpui::prelude::*;
use serde_json::Value;
use std::cell::Cell;

const ID: &str = "ImplicitRelationships";

thread_local! {
    static FETCH_SENT: Cell<bool> = const { Cell::new(false) };
}

fn read_in(state: &State) -> Option<bool> {
    if !state.is_on(ID) {
        return None;
    }
    Some(state.value(ID, "sortByAffinity") == Value::Bool(true))
}

pub(in crate::ui) fn on() -> bool {
    !plugins::bypassed() && plugins::with(read_in).is_some()
}

impl Root {
    pub(in crate::ui) fn implicit_relationships_ensure_fetched(&self) {
        if !on() {
            return;
        }
        if self.active_now.affinity_rows().is_some() {
            return;
        }
        if !FETCH_SENT.with(|c| c.replace(true)) {
            let _ = self.requests.send(Request::Fetch {
                key: super::super::active_now::AFFINITIES.to_owned(),
                route: "/users/@me/affinities/v2/users".to_owned(),
            });
        }
    }

    pub(in crate::ui) fn implicit_relationships_rows(&self) -> Vec<(User, u64)> {
        let Some(sort_by_affinity) = (!plugins::bypassed())
            .then(|| plugins::with(read_in))
            .flatten()
        else {
            return Vec::new();
        };
        let me = self.stores.current_user.as_ref().map(|u| u.id);
        let rows = self.active_now.affinity_rows().unwrap_or_default();
        let mut list: Vec<(u32, f64, User)> = rows
            .iter()
            .filter_map(|row| {
                let uid = row["other_user_id"]
                    .as_str()
                    .and_then(|s| s.parse::<dc_state::Id>().ok())
                    .or_else(|| row["other_user_id"].as_u64())?;
                if Some(uid) == me || self.stores.relationships.contains_key(&uid) {
                    return None;
                }
                let user = self.stores.users.get(&uid)?.clone();
                if user.bot {
                    return None;
                }
                let rank = row["communication_rank"].as_u64().unwrap_or(9999) as u32;
                let prob = row["communication_probability"].as_f64().unwrap_or(0.0);
                Some((rank, prob, user))
            })
            .collect();
        if sort_by_affinity {
            list.sort_by(|a, b| {
                a.0.cmp(&b.0)
                    .then_with(|| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal))
            });
        } else {
            list.sort_by(|a, b| a.2.display_name().cmp(b.2.display_name()));
        }
        list.into_iter().map(|(_, _, u)| (u, 5)).collect()
    }

    pub(in crate::ui) fn implicit_friends_tab_button(
        &self,
        active: bool,
        cx: &mut gpui::Context<Self>,
    ) -> Option<gpui::AnyElement> {
        if !on() {
            return None;
        }
        self.implicit_relationships_ensure_fetched();
        Some(
            gpui::div()
                .id("friends-implicit")
                .mx(gpui::px(8.))
                .h(gpui::px(32.))
                .px(gpui::px(12.))
                .py(gpui::px(4.))
                .rounded(gpui::px(8.))
                .cursor_pointer()
                .flex()
                .items_center()
                .line_height(gpui::px(20.))
                .font_weight(gpui::FontWeight(500.))
                .when(active, |this| {
                    this.bg(color("--background-mod-strong"))
                        .text_color(color("--text-strong"))
                })
                .when(!active, |this| {
                    this.text_color(color("--interactive-text-default"))
                        .hover(|style| style.bg(color("--background-mod-subtle")))
                })
                .on_click(cx.listener(|this, _, window, cx| {
                    this.set_friends_tab(super::super::friends::FriendsTab::Implicit, window, cx);
                }))
                .child("Implicit")
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_by_default_and_reads_sort() {
        let mut state = State::default();
        assert!(read_in(&state).is_none());
        state.set_enabled(ID, true);
        assert_eq!(read_in(&state), Some(true));
    }
}
