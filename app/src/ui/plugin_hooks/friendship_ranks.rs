//! FriendshipRanks (`src/equicordplugins/friendshipRanks`, GPL-3.0-or-later):
//! renders friendship duration rank badges on profiles and chat headers plus the milestone modal.

use super::super::tooltip::{Body, Side, Tip};
use super::super::{Root, color, icon};
use crate::plugins::State;
use crate::plugins::friendship_ranks::{
    RANKS, RankTier, days_friends, format_since_date, rank_for_days,
};
use dc_state::Id;
use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, deferred, div, px, rgba,
};
use serde_json::Value;

const ID: &str = "FriendshipRanks";

#[derive(Clone, Debug)]
pub(in crate::ui) struct RankModal {
    pub title: &'static str,
    pub description: &'static str,
    pub days: u64,
    pub since: Option<String>,
    pub rgb: [u8; 3],
    pub badge_text: &'static str,
    pub friend_name: String,
}

pub(super) fn read_in(state: &State) -> Option<bool> {
    state
        .is_on(ID)
        .then(|| state.value(ID, "showFriendsInChat") == Value::Bool(true))
}

fn current() -> Option<bool> {
    if crate::plugins::bypassed() {
        return None;
    }
    crate::plugins::with(read_in)
}

fn rgba_packed([r, g, b]: [u8; 3], alpha: u8) -> u32 {
    (u32::from(r) << 24) | (u32::from(g) << 16) | (u32::from(b) << 8) | u32::from(alpha)
}

fn best_rank_for(root: &Root, user: Id) -> Option<(&'static RankTier, u64, Option<String>)> {
    if root.stores.relationships.get(&user) != Some(&1) {
        return None;
    }
    let since = root.stores.relationship_since.get(&user)?;
    let now_ms = chrono::Utc::now().timestamp_millis();
    let days = days_friends(since, now_ms)?;
    Some((rank_for_days(days), days, format_since_date(since)))
}

impl Root {
    pub(in crate::ui) fn friendship_rank_badge(
        &self,
        place: &'static str,
        user: Id,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let _show_chat = current()?;
        let (rank, days, since) = best_rank_for(self, user)?;
        let friend_name = self
            .stores
            .users
            .get(&user)
            .map(|u| u.display_name().to_owned())
            .unwrap_or_else(|| user.to_string());
        let modal_data = RankModal {
            title: rank.title,
            description: rank.description,
            days,
            since,
            rgb: rank.rgb,
            badge_text: rank.badge_text,
            friend_name,
        };
        let tip = format!("{} ({}d)", rank.title, days);
        let badge = div()
            .id(SharedString::from(format!(
                "{place}-friendship-rank-{user}"
            )))
            .size(px(20.))
            .rounded_full()
            .bg(rgba(rgba_packed(rank.rgb, 0xff)))
            .cursor_pointer()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .text_size(px(9.))
            .line_height(px(12.))
            .font_weight(FontWeight(700.))
            .text_color(rgba(0x111214ff))
            .child(rank.badge_text)
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.plugin_friendship_rank_modal = Some(modal_data.clone());
                cx.notify();
            }));
        Some(
            self.with_tip(
                format!("{place}-friendship-rank-tip-{user}"),
                Tip::body(Body::Text(tip.into()), Side::Top),
                badge,
                cx,
            )
            .into_any_element(),
        )
    }

    pub(in crate::ui) fn friendship_rank_chat_icon(
        &self,
        author_id: Id,
        message_id: Id,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if current() != Some(true) {
            return None;
        }
        if self
            .stores
            .current_user
            .as_ref()
            .is_some_and(|me| me.id == author_id)
        {
            return None;
        }
        let (rank, days, since) = best_rank_for(self, author_id)?;
        let friend_name = self
            .stores
            .users
            .get(&author_id)
            .map(|u| u.display_name().to_owned())
            .unwrap_or_else(|| author_id.to_string());
        let modal_data = RankModal {
            title: rank.title,
            description: rank.description,
            days,
            since,
            rgb: rank.rgb,
            badge_text: rank.badge_text,
            friend_name,
        };
        let pill = div()
            .id(SharedString::from(format!("chat-friend-rank-{message_id}")))
            .ml(px(4.))
            .size(px(16.))
            .rounded_full()
            .bg(rgba(rgba_packed(rank.rgb, 0xff)))
            .cursor_pointer()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .text_size(px(8.))
            .line_height(px(10.))
            .font_weight(FontWeight(700.))
            .text_color(rgba(0x111214ff))
            .child(rank.badge_text)
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.plugin_friendship_rank_modal = Some(modal_data.clone());
                cx.notify();
            }));
        Some(
            self.with_tip(
                format!("chat-friend-rank-tip-{message_id}"),
                Tip::body(
                    Body::Text(format!("{} — {} days", rank.title, days).into()),
                    Side::Top,
                ),
                pill,
                cx,
            )
            .into_any_element(),
        )
    }

    pub(in crate::ui) fn friendship_rank_modal_layer(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let modal = self.plugin_friendship_rank_modal.as_ref()?;
        let next_tier = RANKS
            .iter()
            .rev()
            .find(|tier| tier.min_days > modal.days)
            .map(|tier| format!("Next tier: {} at {} days", tier.title, tier.min_days))
            .unwrap_or_else(|| "Highest tier unlocked".to_owned());
        let subtitle = match &modal.since {
            Some(since) => format!(
                "Friends with {} for {} days (since {})",
                modal.friend_name, modal.days, since
            ),
            None => format!("Friends with {} for {} days", modal.friend_name, modal.days),
        };
        let card = div()
            .id("friendship-rank-modal")
            .occlude()
            .w(px(360.))
            .p(px(20.))
            .rounded(px(12.))
            .border_1()
            .border_color(color("--border-normal"))
            .bg(color("--background-surface-high"))
            .flex()
            .flex_col()
            .gap(px(12.))
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .child(
                                div()
                                    .size(px(36.))
                                    .rounded_full()
                                    .bg(rgba(rgba_packed(modal.rgb, 0xff)))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(px(12.))
                                    .font_weight(FontWeight(700.))
                                    .text_color(rgba(0x111214ff))
                                    .child(modal.badge_text),
                            )
                            .child(
                                div()
                                    .text_size(px(18.))
                                    .font_weight(FontWeight(700.))
                                    .text_color(color("--text-strong"))
                                    .child(modal.title),
                            ),
                    )
                    .child(
                        div()
                            .id("friendship-rank-close")
                            .size(px(28.))
                            .rounded(px(6.))
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .justify_center()
                            .hover(|style| style.bg(color("--background-mod-subtle")))
                            .child(icon("modal_close", 16., "--interactive-icon-default"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.plugin_friendship_rank_modal = None;
                                cx.notify();
                            })),
                    ),
            )
            .child(
                div()
                    .text_size(px(14.))
                    .line_height(px(20.))
                    .text_color(color("--text-default"))
                    .child(modal.description),
            )
            .child(
                div()
                    .text_size(px(13.))
                    .line_height(px(18.))
                    .text_color(color("--text-muted"))
                    .child(subtitle),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .line_height(px(16.))
                    .text_color(color("--text-subtle"))
                    .child(next_tier),
            );

        Some(
            deferred(
                div()
                    .id("friendship-rank-modal-layer")
                    .occlude()
                    .absolute()
                    .inset_0()
                    .bg(color("--background-scrim"))
                    .flex()
                    .items_center()
                    .justify_center()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.plugin_friendship_rank_modal = None;
                        cx.notify();
                    }))
                    .child(card),
            )
            .with_priority(1)
            .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_state_disables_friendship_ranks_and_chat_toggle() {
        assert_eq!(read_in(&State::default()), None);
        let mut state = State::default();
        state.set_enabled(ID, true);
        assert_eq!(read_in(&state), Some(false));
        state.set_value(ID, "showFriendsInChat", &Value::Bool(true));
        assert_eq!(read_in(&state), Some(true));
    }
}
