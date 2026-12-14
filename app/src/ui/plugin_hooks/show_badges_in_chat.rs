//! ShowBadgesInChat (Equicord `src/equicordplugins/showBadgesInChat`, GPL-3.0-or-later):
//! renders Discord profile and Nitro badges beside message authors' names in chat headers.

use super::super::tooltip::{Body, Side, Tip};
use super::super::{Root, cdn, color};
use crate::plugins::State;
use dc_state::{Id, User};
use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, img, px,
};
use serde_json::Value;

const ID: &str = "ShowBadgesInChat";

/// `(flag_bit, tooltip, cdn_badge_icon_hash)` matching Equicord `discordBadges` + Active Developer.
pub(super) const DISCORD_BADGES: &[(u8, &str, &str)] = &[
    (0, "Discord Staff", "5e74e9b61934fc1f67c65515d1f7e60d"),
    (
        1,
        "Partnered Server Owner",
        "3f9748e53446a137a052f3454e2de41e",
    ),
    (2, "HypeSquad Events", "bf01d1073931f921909045f3a39fd264"),
    (6, "HypeSquad Bravery", "8a88d63823d8a71cd5e390baa45efa02"),
    (
        7,
        "HypeSquad Brilliance",
        "011940fd013da3f7fb926e4a1cd2e618",
    ),
    (8, "HypeSquad Balance", "3aa41de486fa12454c3761e8e223442e"),
    (3, "Discord Bug Hunter", "2717692c7dca7289b35297368a940dd0"),
    (14, "Discord Bug Hunter", "848f79194d4be5ff5f81505cbd0ce1e6"),
    (
        17,
        "Early Verified Bot Developer",
        "6df5892e0f35b051f8b61eace34f4967",
    ),
    (9, "Early Supporter", "7060786766c9c840eb3019e725d2b358"),
    (
        18,
        "Moderator Programs Alumni",
        "fee1624003e2fee35cb398e125dc479b",
    ),
    (22, "Active Developer", "6bdc42827a38498929a4920da12695d9"),
];

const NITRO_HASH: &str = "2ba85e8026a8614b640c2837bcdfe56b";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Settings {
    pub show_discord_profile: bool,
    pub discord_profile_pos: i64,
    pub show_discord_nitro: bool,
    pub discord_nitro_pos: i64,
}

pub(super) fn read_in(state: &State) -> Option<Settings> {
    if !state.is_on(ID) {
        return None;
    }
    Some(Settings {
        show_discord_profile: state.value(ID, "showDiscordProfile") != Value::Bool(false),
        discord_profile_pos: state
            .value(ID, "DiscordProfilePosition")
            .as_i64()
            .unwrap_or(6),
        show_discord_nitro: state.value(ID, "showDiscordNitro") != Value::Bool(false),
        discord_nitro_pos: state
            .value(ID, "DiscordNitroPosition")
            .as_i64()
            .unwrap_or(7),
    })
}

/// Whether the plugin is active (not bypassed).
pub(in crate::ui) fn on() -> bool {
    !crate::plugins::bypassed() && crate::plugins::with(|state| state.is_on(ID))
}

fn current() -> Option<Settings> {
    if crate::plugins::bypassed() {
        return None;
    }
    crate::plugins::with(read_in)
}

/// Resolves standard Discord public-flag badges for `flags`.
pub(super) fn discord_flag_badges(flags: u64) -> Vec<(&'static str, &'static str)> {
    DISCORD_BADGES
        .iter()
        .filter(|(bit, _, _)| (flags & (1u64 << bit)) != 0)
        .map(|(_, label, hash)| (*label, *hash))
        .collect()
}

impl Root {
    fn chat_badge_icon(
        &self,
        key: String,
        label: String,
        icon_hash: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let img_key = format!("badge:{icon_hash}");
        let pic = self.images.get(&img_key).cloned();
        if pic.is_none() {
            self.want_image(img_key, cdn::badge_icon(icon_hash), cx);
        }
        let target = div()
            .id(SharedString::from(key.clone()))
            .ml(px(3.))
            .mt(px(1.))
            .size(px(18.))
            .flex_none()
            .children(pic.map(|picture| img(picture).size(px(18.))));
        self.with_tip(
            format!("{key}-tip"),
            Tip::body(Body::Text(label.into()), Side::Top),
            target,
            cx,
        )
        .into_any_element()
    }

    /// Author profile & Nitro badges rendered beside names in chat headers.
    pub(in crate::ui) fn show_badges_in_chat(
        &self,
        user: &User,
        message_id: Id,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let Some(settings) = current() else {
            return Vec::new();
        };
        let mut groups: Vec<(i64, Vec<AnyElement>)> = Vec::new();
        let cached_profile = self.fetched.get(&format!("profile:{}", user.id));

        if settings.show_discord_profile {
            let mut list = Vec::new();
            let flags = user.public_flags | user.flags;
            for (idx, (label, hash)) in discord_flag_badges(flags).into_iter().enumerate() {
                list.push(self.chat_badge_icon(
                    format!("sbic-{message_id}-{}-flag-{idx}", user.id),
                    label.to_owned(),
                    hash,
                    cx,
                ));
            }
            if list.is_empty()
                && let Some(body) = cached_profile
            {
                for (idx, badge) in super::super::profile::display_badges(body, self.guild)
                    .into_iter()
                    .enumerate()
                {
                    let Some(hash) = badge["icon"].as_str() else {
                        continue;
                    };
                    let id = badge["id"].as_str().unwrap_or_default();
                    if id == "premium" || id.starts_with("premium_tenure") {
                        continue;
                    }
                    let label = badge["description"].as_str().unwrap_or("Badge").to_owned();
                    list.push(self.chat_badge_icon(
                        format!("sbic-{message_id}-{}-prof-{idx}", user.id),
                        label,
                        hash,
                        cx,
                    ));
                }
            }
            if !list.is_empty() {
                groups.push((settings.discord_profile_pos, list));
            }
        }

        if settings.show_discord_nitro
            && let Some(body) = cached_profile
            && body["premium_since"]
                .as_str()
                .is_some_and(|s| !s.is_empty())
        {
            let el = self.chat_badge_icon(
                format!("sbic-{message_id}-{}-nitro", user.id),
                "Discord Nitro".to_owned(),
                NITRO_HASH,
                cx,
            );
            groups.push((settings.discord_nitro_pos, vec![el]));
        }

        if !groups.is_empty() {
            crate::plugins::note(ID);
        }
        groups.sort_by_key(|(pos, _)| *pos);
        groups.into_iter().flat_map(|(_, items)| items).collect()
    }

    /// Card section managing badge visibility and relative display order.
    pub(in crate::ui) fn show_badges_in_chat_settings(&self, cx: &mut Context<Self>) -> AnyElement {
        let profile_on =
            crate::plugins::with(|s| s.value(ID, "showDiscordProfile") != Value::Bool(false));
        let nitro_on =
            crate::plugins::with(|s| s.value(ID, "showDiscordNitro") != Value::Bool(false));
        let p_pos =
            crate::plugins::with(|s| s.value(ID, "DiscordProfilePosition").as_i64().unwrap_or(6));
        let n_pos =
            crate::plugins::with(|s| s.value(ID, "DiscordNitroPosition").as_i64().unwrap_or(7));

        let row = |id: &'static str, title: &'static str, key: &'static str, on: bool, pos: i64| {
            div()
                .h(px(38.))
                .px(px(12.))
                .rounded(px(8.))
                .bg(color("--background-base-lower"))
                .border_1()
                .border_color(color("--border-subtle"))
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_size(px(14.))
                        .text_color(color("--text-strong"))
                        .child(format!("{title} (order {pos})")),
                )
                .child(
                    div()
                        .id(id)
                        .px(px(10.))
                        .h(px(26.))
                        .rounded(px(6.))
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .bg(color("--control-secondary-background-default"))
                        .hover(|style| style.bg(color("--control-secondary-background-hover")))
                        .text_size(px(12.))
                        .font_weight(FontWeight(500.))
                        .text_color(color("--control-secondary-text-default"))
                        .child(if on { "Enabled" } else { "Hidden" })
                        .on_click(cx.listener(move |_, _, _, cx| {
                            crate::plugins::update(|state| {
                                state.set_value(ID, key, &Value::Bool(!on));
                            });
                            cx.notify();
                        })),
                )
        };

        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(row(
                "sbic-toggle-profile",
                "Discord Profile Badges",
                "showDiscordProfile",
                profile_on,
                p_pos,
            ))
            .child(row(
                "sbic-toggle-nitro",
                "Discord Nitro Badge (when profile cached)",
                "showDiscordNitro",
                nitro_on,
                n_pos,
            ))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_state_and_flag_decoding_follow_show_badges_in_chat() {
        assert!(read_in(&State::default()).is_none());
        let mut state = State::default();
        state.set_enabled(ID, true);
        let s = read_in(&state).unwrap();
        assert!(s.show_discord_profile);
        assert!(s.show_discord_nitro);
        assert_eq!(s.discord_profile_pos, 6);
        assert_eq!(s.discord_nitro_pos, 7);

        let flags = (1u64 << 0) | (1u64 << 6) | (1u64 << 22);
        let decoded = discord_flag_badges(flags);
        assert_eq!(decoded.len(), 3);
        assert_eq!(decoded[0].0, "Discord Staff");
        assert_eq!(decoded[1].0, "HypeSquad Bravery");
        assert_eq!(decoded[2].0, "Active Developer");
    }
}
