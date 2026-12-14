//! MoreUserTags (Equicord `src/equicordplugins/moreUserTags`, GPL-3.0-or-later): renders extra role/webhook
//! tags beside names in message headers, the member list and profiles, and controls `APP` tag visibility and text.
//! Not part of the pinned client.

use super::super::{Root, color};
use crate::plugins::State;
use crate::plugins::more_user_tags::{Settings, TagQuery, resolve_tag};
use dc_state::{Id, Message, User};
use gpui::{AnyElement, FontWeight, IntoElement, ParentElement, Styled, div, px};
use serde_json::Value;

const ID: &str = "MoreUserTags";

pub(super) fn read(state: &State) -> Option<Settings> {
    if !state.is_on(ID) {
        return None;
    }
    let flag = |key| state.value(ID, key) == Value::Bool(true);
    let mut settings = Settings {
        dont_show_for_bots: flag("dontShowForBots"),
        dont_show_bot_tag: flag("dontShowBotTag"),
        show_webhook_tag_fully: flag("showWebhookTagFully"),
        no_apps_allowed: flag("noAppsAllowed"),
        ..Settings::default()
    };
    settings.parse_tag_settings(&state.value(ID, "tagSettings"));
    Some(settings)
}

fn current() -> Option<Settings> {
    if crate::plugins::bypassed() {
        return None;
    }
    crate::plugins::with(read)
}

/// `dontShowBotTag`: hides Discord's own `APP` / `BOT` tag when `MoreUserTags` is on and the switch is enabled.
pub(in crate::ui) fn hides_bot_tag() -> bool {
    !crate::plugins::bypassed() && crate::plugins::with(hides_bot_tag_in)
}

/// `noAppsAllowed`: replaces Discord's `APP` text with `BOT` while `MoreUserTags` is on.
pub(in crate::ui) fn replaces_app_with_bot() -> bool {
    !crate::plugins::bypassed() && crate::plugins::with(app_tag_text_in) == "BOT"
}

pub(super) fn app_tag_text_in(state: &State) -> &'static str {
    if read(state).is_some_and(|settings| settings.no_apps_allowed) {
        "BOT"
    } else {
        "APP"
    }
}

pub(super) fn hides_bot_tag_in(state: &State) -> bool {
    read(state).is_some_and(|settings| settings.dont_show_bot_tag)
}

fn render_tag_pill(text: String, cozy: bool) -> AnyElement {
    div()
        .ml(px(4.))
        .when(cozy, |this| this.mt(px(3.6)))
        .h(px(if cozy { 15. } else { 16. }))
        .px(px(if cozy { 4.4 } else { 4. }))
        .rounded(px(4.))
        .flex()
        .flex_none()
        .items_center()
        .bg(color("--background-brand"))
        .text_color(color("--white"))
        .child(
            div()
                .text_size(px(if cozy { 12.8 } else { 12. }))
                .line_height(px(if cozy { 15. } else { 16. }))
                .font_weight(FontWeight(600.))
                .child(text),
        )
        .into_any_element()
}

use gpui::prelude::FluentBuilder as _;

impl Root {
    fn more_user_tags_resolve(
        &self,
        user: &User,
        guild_id: Option<Id>,
        channel_id: Option<Id>,
        message: Option<&Message>,
        is_chat: bool,
    ) -> Option<String> {
        let settings = current()?;
        let guild = guild_id.and_then(|id| self.stores.guild(id));
        let channel = channel_id.and_then(|id| {
            guild
                .and_then(|g| g.channels.iter().find(|c| c.id == id))
                .or_else(|| {
                    self.stores
                        .guilds
                        .iter()
                        .flat_map(|g| g.channels.iter())
                        .find(|c| c.id == id)
                })
        });
        let guild = guild.or_else(|| channel_id.and_then(|id| self.stores.guild_of_channel(id)));
        let roles: Vec<Id> = guild
            .and_then(|g| self.stores.members.get(g.id, user.id))
            .map(|m| m.roles.clone())
            .unwrap_or_default();
        let is_followed_message = message.is_some_and(|m| {
            m.kind == 0 && (m.reference_id.is_some() || m.reference_guild_id.is_some())
        });
        resolve_tag(
            &settings,
            &TagQuery {
                user_id: user.id,
                bot: user.bot,
                non_user_bot: user.non_user_bot(),
                is_chat,
                is_webhook_message: message.is_some_and(|m| m.webhook_id.is_some()),
                is_followed_message,
                guild,
                channel,
                roles: &roles,
            },
        )
    }

    /// Tag rendered in a message header (`renderMessageDecoration`).
    pub(in crate::ui) fn more_user_tags_message_tag(
        &self,
        message: &Message,
    ) -> Option<AnyElement> {
        let text = self.more_user_tags_resolve(
            &message.author,
            self.guild,
            Some(message.channel_id),
            Some(message),
            true,
        )?;
        Some(render_tag_pill(text, true))
    }

    /// Tag rendered in the member list (`renderMemberListDecorator`).
    pub(in crate::ui) fn more_user_tags_member_tag(&self, user: &User) -> Option<AnyElement> {
        let text = self.more_user_tags_resolve(user, self.guild, self.channel, None, false)?;
        Some(render_tag_pill(text, false))
    }

    /// Tag rendered beside a user's display name in a profile popout or modal (`renderNicknameIcon`).
    pub(in crate::ui) fn more_user_tags_profile_tag(
        &self,
        user: &User,
        guild_id: Option<Id>,
    ) -> Option<AnyElement> {
        let channel = if guild_id == self.guild {
            self.channel
        } else {
            None
        };
        let text = self.more_user_tags_resolve(user, guild_id, channel, None, false)?;
        Some(render_tag_pill(text, false))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_tag_flags_are_inactive_while_off() {
        let mut state = State::default();
        assert_eq!(read(&state), None);
        assert!(!hides_bot_tag_in(&state));
        assert_eq!(app_tag_text_in(&state), "APP");

        state.set_enabled(ID, true);
        state.set_value(ID, "dontShowBotTag", &Value::Bool(true));
        state.set_value(ID, "noAppsAllowed", &Value::Bool(true));
        assert!(hides_bot_tag_in(&state));
        assert_eq!(app_tag_text_in(&state), "BOT");
    }
}
