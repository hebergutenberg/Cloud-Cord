//! ChannelBadges (`src/equicordplugins/channelBadges`, GPL-3.0-or-later):
//! draws channel type and status badges next to channel and thread rows in the sidebar.

use super::super::tooltip::{Body, Side, Tip};
use super::super::{Root, color};
use crate::plugins::State;
use crate::plugins::channel_badges::{
    BadgeSpec, LOCKED_BADGE_ID, NSFW_BADGE_ID, RULES_BADGE_ID, ResolvedBadge, UNKNOWN_BADGE_ID,
    resolve_badges,
};
use dc_state::Channel;
use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString,
    Styled, div, px, rgba,
};
use serde_json::Value;

const ID: &str = "ChannelBadges";

fn read_specs_in(state: &State) -> Option<(bool, Vec<BadgeSpec>)> {
    if !state.is_on(ID) {
        return None;
    }
    let flag = |k: &str| state.value(ID, k) == Value::Bool(true);
    let text = |k: &str| state.value(ID, k).as_str().unwrap_or_default().to_owned();
    let row = |type_id, enabled, label, badge_color, default_label| BadgeSpec {
        type_id,
        enabled,
        label,
        color: badge_color,
        default_label,
    };
    let one = flag("oneBadgePerChannel");
    let specs = vec![
        row(
            0,
            flag("showTextBadge"),
            text("textBadgeLabel"),
            text("textBadgeColor"),
            "Text",
        ),
        row(
            2,
            flag("showVoiceBadge"),
            text("voiceBadgeLabel"),
            text("voiceBadgeColor"),
            "Voice",
        ),
        row(
            4,
            flag("showCategoryBadge"),
            text("categoryBadgeLabel"),
            text("categoryBadgeColor"),
            "Category",
        ),
        row(
            5,
            flag("showAnnouncementBadge"),
            text("announcementBadgeLabel"),
            text("announcementBadgeColor"),
            "News",
        ),
        row(
            10,
            flag("showAnnouncementThreadBadge"),
            text("announcementThreadBadgeLabel"),
            text("announcementThreadBadgeColor"),
            "News Thread",
        ),
        row(
            11,
            flag("showPublicThreadBadge"),
            text("publicThreadBadgeLabel"),
            text("publicThreadBadgeColor"),
            "Thread",
        ),
        row(
            12,
            flag("showPrivateThreadBadge"),
            text("privateThreadBadgeLabel"),
            text("privateThreadBadgeColor"),
            "Private Thread",
        ),
        row(
            13,
            flag("showStageBadge"),
            text("stageBadgeLabel"),
            text("stageBadgeColor"),
            "Stage",
        ),
        row(
            14,
            flag("showDirectoryBadge"),
            text("directoryBadgeLabel"),
            text("directoryBadgeColor"),
            "Directory",
        ),
        row(
            15,
            flag("showForumBadge"),
            text("forumBadgeLabel"),
            text("forumBadgeColor"),
            "Forum",
        ),
        row(
            16,
            flag("showMediaBadge"),
            text("mediaBadgeLabel"),
            text("mediaBadgeColor"),
            "Media",
        ),
        row(
            NSFW_BADGE_ID,
            flag("showNSFWBadge"),
            text("nsfwBadgeLabel"),
            text("nsfwBadgeColor"),
            "NSFW",
        ),
        row(
            LOCKED_BADGE_ID,
            flag("showLockedBadge"),
            text("lockedBadgeLabel"),
            text("lockedBadgeColor"),
            "Locked",
        ),
        row(
            RULES_BADGE_ID,
            flag("showRulesBadge"),
            text("rulesBadgeLabel"),
            text("rulesBadgeColor"),
            "Rules",
        ),
        row(
            UNKNOWN_BADGE_ID,
            flag("showUnknownBadge"),
            text("unknownBadgeLabel"),
            text("unknownBadgeColor"),
            "Unknown",
        ),
    ];
    Some((one, specs))
}

pub(super) fn badges_for(
    channel_type: u64,
    is_locked: bool,
    is_nsfw: bool,
    is_rules: bool,
) -> Vec<ResolvedBadge> {
    if crate::plugins::bypassed() {
        return Vec::new();
    }
    let Some((one, specs)) = crate::plugins::with(read_specs_in) else {
        return Vec::new();
    };
    resolve_badges(channel_type, is_locked, is_nsfw, is_rules, one, &specs)
}

fn channel_type_number(channel: &Channel) -> u64 {
    match channel.kind {
        dc_state::ChannelKind::Text => 0,
        dc_state::ChannelKind::Voice => 2,
        dc_state::ChannelKind::Category => 4,
        dc_state::ChannelKind::Other(n) => n,
    }
}

fn render_badge_pills(
    root: &Root,
    key_prefix: String,
    badges: Vec<ResolvedBadge>,
    cx: &mut Context<Root>,
) -> Option<AnyElement> {
    if badges.is_empty() {
        return None;
    }
    let children = badges.into_iter().map(|badge| {
        let mut chip = div()
            .id(SharedString::from(format!("{key_prefix}-{}", badge.id)))
            .px(px(4.))
            .h(px(15.))
            .rounded(px(4.))
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .text_size(px(10.))
            .line_height(px(12.))
            .font_weight(FontWeight(600.))
            .text_color(color("--white"));
        if let Some([r, g, b]) = badge.rgb {
            let lum = 0.2126 * f32::from(r) + 0.7152 * f32::from(g) + 0.0722 * f32::from(b);
            let packed = (u32::from(r) << 24) | (u32::from(g) << 16) | (u32::from(b) << 8) | 0xff;
            chip = chip.bg(rgba(packed));
            if lum > 165.0 {
                chip = chip.text_color(rgba(0x111214ff));
            }
        } else {
            chip = chip.bg(color("--background-mod-strong"));
        }
        let chip = chip.child(badge.label);
        root.with_tip(
            format!("{key_prefix}-tip-{}", badge.id),
            Tip::body(Body::Text(badge.tooltip.into()), Side::Top),
            chip,
            cx,
        )
        .into_any_element()
    });
    Some(
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(3.))
            .children(children)
            .into_any_element(),
    )
}

impl Root {
    pub(in crate::ui) fn channel_badges_for_channel(
        &self,
        channel: &Channel,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let is_locked = !self.can_in_channel(channel, dc_state::permissions::VIEW_CHANNEL)
            || (!matches!(
                channel.kind,
                dc_state::ChannelKind::Voice | dc_state::ChannelKind::Other(13)
            ) && !self.can_in_channel(channel, dc_state::permissions::SEND_MESSAGES));
        let is_rules = self
            .current_guild()
            .and_then(|guild| guild.rules_channel_id)
            == Some(channel.id);
        let badges = badges_for(
            channel_type_number(channel),
            is_locked,
            channel.nsfw,
            is_rules,
        );
        render_badge_pills(self, format!("cb-ch-{}", channel.id), badges, cx)
    }

    pub(in crate::ui) fn channel_badges_for_thread(
        &self,
        thread: &dc_state::Thread,
        nsfw: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let is_locked = thread.locked || thread.archived;
        let badges = badges_for(thread.kind, is_locked, nsfw, false);
        render_badge_pills(self, format!("cb-th-{}", thread.id), badges, cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_state_and_settings_follow_channel_badges() {
        assert!(read_specs_in(&State::default()).is_none());
        let mut state = State::default();
        state.set_enabled(ID, true);
        let (one, specs) = read_specs_in(&state).expect("specs when enabled");
        assert!(!one);
        assert_eq!(specs.len(), 15);
        assert_eq!(resolve_badges(0, false, false, false, one, &specs).len(), 1);
    }
}
