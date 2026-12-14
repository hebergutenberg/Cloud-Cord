//! BetterInvites (Equicord `src/equicordplugins/betterInvites`, GPL-3.0-or-later):
//! invite expiration tooltip, inviter profile header, and discoverable server preview on click.

use super::super::tooltip::{Body, Side, Tip};
use super::super::{Root, color, icon};
use crate::net::Request;
use crate::plugins::State;
use dc_state::{ChannelKind, Id};
use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, img, px,
};
use serde_json::{Value, json};

const ID: &str = "BetterInvites";

pub(in crate::ui) fn on_in(state: &State) -> bool {
    state.is_on(ID)
}

/// Whether `BetterInvites` is enabled cleanly.
pub(in crate::ui) fn on() -> bool {
    !crate::plugins::bypassed() && crate::plugins::with(on_in)
}

/// Formats an invite's ISO 8601 `expires_at` timestamp into a tooltip label.
pub(in crate::ui) fn expiry_label(expires_at: &str, now_secs: i64) -> Option<String> {
    let parsed = chrono::DateTime::parse_from_rfc3339(expires_at.trim()).ok()?;
    let delta = parsed.timestamp() - now_secs;
    if delta <= 0 {
        return Some("This invite has expired".to_owned());
    }
    let rel = if delta < 60 {
        "in less than a minute".to_owned()
    } else if delta < 3600 {
        let mins = delta / 60;
        if mins == 1 {
            "in 1 minute".to_owned()
        } else {
            format!("in {mins} minutes")
        }
    } else if delta < 86400 {
        let hrs = delta / 3600;
        if hrs == 1 {
            "in 1 hour".to_owned()
        } else {
            format!("in {hrs} hours")
        }
    } else {
        let days = delta / 86400;
        if days == 1 {
            "in 1 day".to_owned()
        } else {
            format!("in {days} days")
        }
    };
    Some(format!("This invite will expire {rel}"))
}

/// Formats the inviter header subtitle shown above invite details.
pub(in crate::ui) fn inviter_headline(
    inviter_name: &str,
    is_self: bool,
    guild_name: &str,
) -> String {
    if is_self {
        format!("You sent an invite to join {guild_name}")
    } else {
        format!("{inviter_name} invited you to {guild_name}")
    }
}

/// Whether the invite's guild metadata includes the `DISCOVERABLE` feature flag.
pub(in crate::ui) fn is_discoverable(guild: &Value) -> bool {
    guild["features"]
        .as_array()
        .is_some_and(|feats| feats.iter().any(|f| f.as_str() == Some("DISCOVERABLE")))
}

impl Root {
    /// Small info icon tooltip describing when the invite expires.
    pub(in crate::ui) fn better_invites_expiry_badge(
        &self,
        key: &str,
        body: &Value,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !on() {
            return None;
        }
        let expires_at = body["expires_at"].as_str()?;
        let label = expiry_label(expires_at, chrono::Utc::now().timestamp())?;
        crate::plugins::note(ID);
        let tip = div()
            .id(SharedString::from(format!("bi-expiry-{key}")))
            .size(px(18.))
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .child(icon("circle_info", 14., "--text-muted"));
        Some(
            self.with_tip(
                format!("bi-expiry-tip-{key}"),
                Tip::body(Body::Text(label.into()), Side::Top),
                tip,
                cx,
            )
            .into_any_element(),
        )
    }

    /// Inviter avatar + label row above the online/member counts; clicking the avatar opens their profile.
    pub(in crate::ui) fn better_invites_inviter_row(
        &self,
        key: &str,
        body: &Value,
        guild_name: &str,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !on() {
            return None;
        }
        let inviter = body.get("inviter")?.as_object()?;
        let uid = inviter.get("id")?.as_str()?.parse::<Id>().ok()?;
        let global_name = inviter
            .get("global_name")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty());
        let username = inviter
            .get("username")
            .and_then(Value::as_str)
            .unwrap_or("Unknown");
        let display = global_name.unwrap_or(username);
        let is_self = self
            .stores
            .current_user
            .as_ref()
            .is_some_and(|me| me.id == uid);
        let headline = inviter_headline(display, is_self, guild_name);
        let avatar_hash = inviter.get("avatar").and_then(Value::as_str);
        let picture = avatar_hash.and_then(|hash| {
            let img_key = format!("bi-inviter:{uid}:{hash}");
            if let Some(pic) = self.images.get(&img_key).cloned() {
                return Some(pic);
            }
            self.want_image(
                img_key,
                format!("https://cdn.discordapp.com/avatars/{uid}/{hash}.webp?size=80"),
                cx,
            );
            None
        });
        crate::plugins::note(ID);
        Some(
            div()
                .mt(px(4.))
                .mb(px(4.))
                .flex()
                .items_center()
                .gap(px(6.))
                .child(
                    div()
                        .id(SharedString::from(format!("bi-inviter-{key}-{uid}")))
                        .size(px(18.))
                        .flex_none()
                        .rounded_full()
                        .overflow_hidden()
                        .bg(color("--background-mod-subtle"))
                        .cursor_pointer()
                        .children(picture.map(|pic| img(pic).size(px(18.)).rounded_full()))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.open_full_profile(uid, window, cx);
                        })),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .truncate()
                        .text_size(px(12.))
                        .line_height(px(16.))
                        .text_color(color("--text-muted"))
                        .child(headline),
                )
                .into_any_element(),
        )
    }

    /// Previews (lurks) a discoverable guild or jumps to it if already joined.
    pub(in crate::ui) fn better_invites_preview_guild(
        &mut self,
        guild_id: Id,
        cx: &mut Context<Self>,
    ) {
        if !on() {
            return;
        }
        crate::plugins::note(ID);
        if let Some(guild) = self.stores.guild(guild_id) {
            let channel = guild
                .channels
                .iter()
                .find(|ch| ch.kind == ChannelKind::Text)
                .map(|ch| ch.id);
            self.select(guild_id, channel);
            cx.notify();
            return;
        }
        self.stores.lurking_guilds.insert(guild_id);
        let _ = self.requests.send(Request::Rest {
            key: Some(format!("better-invites:lurk:{guild_id}")),
            method: reqwest::Method::PUT,
            route: format!("/guilds/{guild_id}/members/@me?lurker=true"),
            body: Some(json!({})),
        });
        self.select(guild_id, None);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_state_disables_better_invites_and_formats_expiry() {
        assert!(!on_in(&State::default()));
        let mut state = State::default();
        state.set_enabled(ID, true);
        assert!(on_in(&state));

        let base = chrono::DateTime::parse_from_rfc3339("2026-11-28T14:00:00Z")
            .expect("valid timestamp")
            .timestamp();
        assert_eq!(
            expiry_label("2026-11-28T14:00:00Z", base),
            Some("This invite has expired".to_owned())
        );
        assert_eq!(
            expiry_label("2026-11-28T15:00:00+00:00", base),
            Some("This invite will expire in 1 hour".to_owned())
        );
        assert_eq!(
            expiry_label("2026-11-28T16:00:00+00:00", base),
            Some("This invite will expire in 2 hours".to_owned())
        );
        assert_eq!(
            inviter_headline("Alex", false, "Rustaceans"),
            "Alex invited you to Rustaceans"
        );
        assert_eq!(
            inviter_headline("Alex", true, "Rustaceans"),
            "You sent an invite to join Rustaceans"
        );
        assert!(is_discoverable(
            &json!({ "features": ["COMMUNITY", "DISCOVERABLE"] })
        ));
        assert!(!is_discoverable(&json!({ "features": ["COMMUNITY"] })));
    }
}
