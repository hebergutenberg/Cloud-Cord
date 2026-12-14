//! Profile banner precedence, popout size and CDN routes (527212/851767/207634/486020).
use super::Root;
use dc_state::Id;
use serde_json::Value;
use std::sync::Arc;

/// CDN width requested for static user banners (`getUserBannerURL`, module 486020): `600` at 1x so
/// full-profile modals never upscale a `300px` thumbnail, scaling up to `1024` on HiDPI displays.
pub(super) fn banner_side(dpr: f32) -> u32 {
    super::cdn::side_for(600., dpr).clamp(600, 1024)
}

pub(super) fn banner_source(user: Id, guild: Option<Id>, body: &Value) -> Option<(String, String)> {
    banner_source_at(
        user,
        guild,
        body,
        banner_side(super::media_image::pixel_ratio()),
    )
}

pub(super) fn banner_source_at(
    user: Id,
    guild: Option<Id>,
    body: &Value,
    side: u32,
) -> Option<(String, String)> {
    let member = &body["guild_member_profile"];
    let member_guild = member["guild_id"]
        .as_str()
        .and_then(|id| id.parse::<Id>().ok());
    let scoped = guild
        .filter(|guild| Some(*guild) == member_guild)
        .zip(member["banner"].as_str());
    let own = if let Some((guild, hash)) = scoped {
        Some(format!(
            "https://cdn.discordapp.com/guilds/{guild}/users/{user}/banners/{hash}.png?size={side}"
        ))
    } else {
        body["user_profile"]["banner"]
            .as_str()
            .or_else(|| body["user"]["banner"].as_str())
            .map(|hash| format!("https://cdn.discordapp.com/banners/{user}/{hash}.png?size={side}"))
    };
    // Not in the pinned client: USRBG's banner in its place (`plugin_hooks/usrbg.rs`).
    let url = super::plugin_hooks::usrbg_banner(user, own.is_some()).or(own)?;
    Some((format!("profile-banner:{url}"), url))
}

/// The banner file of a user whose banner is animated (`a_`), asked for the way module 486020 (`getUserBannerURL`)
/// does: `webp` at a power-of-two size with `animated=true`.
pub(super) fn live_banner_source(
    user: Id,
    guild: Option<Id>,
    body: &Value,
    side: u32,
) -> Option<(String, String)> {
    let member = &body["guild_member_profile"];
    let member_guild = member["guild_id"]
        .as_str()
        .and_then(|id| id.parse::<Id>().ok());
    let scoped = guild
        .filter(|guild| Some(*guild) == member_guild)
        .zip(member["banner"].as_str());
    let (base, hash) = if let Some((guild, hash)) = scoped {
        (
            format!("https://cdn.discordapp.com/guilds/{guild}/users/{user}/banners/{hash}"),
            hash,
        )
    } else {
        let hash = body["user_profile"]["banner"].as_str()?;
        (
            format!("https://cdn.discordapp.com/banners/{user}/{hash}"),
            hash,
        )
    };
    // Not in the pinned client: USRBG's banner replaces this one (`plugin_hooks/usrbg.rs`).
    if super::plugin_hooks::usrbg_banner(user, true).is_some() {
        return None;
    }
    super::avatar_play::is_animated(hash).then(|| {
        (
            format!("banner-live:{base}:{side}"),
            super::avatar_play::animated_url(&base, side),
        )
    })
}

impl Root {
    /// The playing banner of a profile shown in a `width` x `height` box, or `None` when it is still. A profile card
    /// plays its banner whenever it is shown (module 891522 draws it as hovered).
    pub(super) fn live_banner(
        &self,
        user: Id,
        width: f32,
        height: f32,
        cx: &mut gpui::Context<Self>,
    ) -> Option<gpui::AnyElement> {
        self.live_banner_in(user, self.guild, width, height, cx)
    }

    pub(super) fn live_banner_in(
        &self,
        user: Id,
        guild: Option<Id>,
        width: f32,
        height: f32,
        cx: &mut gpui::Context<Self>,
    ) -> Option<gpui::AnyElement> {
        use gpui::{IntoElement, ParentElement, Styled, div};
        let body = self.fetched.get(&format!("profile:{user}"))?;
        let scale = self.ui_scale.get();
        let side = super::avatar_play::file_side(width, scale);
        let (key, url) = live_banner_source(user, guild, body, side)?;
        let always = super::plugin_hooks::always_animate(super::plugin_hooks::AnimatePart::Icons);
        let focused = super::motion::effective_focus(
            super::motion::window_active(),
            super::motion::window_visible(),
            always && !super::voice_video::is_fake_unfocused(),
        );
        if !super::avatar_play::should_animate(
            focused,
            true,
            super::motion::reduced(),
            true,
            self.pref_on("animate_gifs", true),
        ) {
            return None;
        }
        let Some(image) = self.images.get(&key).cloned() else {
            self.want_image(key, url, cx);
            return None;
        };
        let pixels = (
            (width * scale).round() as u32,
            (height * scale).round() as u32,
        );
        Some(
            div()
                .absolute()
                .size_full()
                .child(self.gif_art_pixels(&key, image, pixels, 0., None, cx))
                .into_any_element(),
        )
    }

    pub(super) fn profile_banner_image(&self, user: Id) -> Option<Arc<gpui::Image>> {
        self.profile_banner_image_in(user, self.guild)
    }

    pub(super) fn profile_banner_image_in(
        &self,
        user: Id,
        guild: Option<Id>,
    ) -> Option<Arc<gpui::Image>> {
        let body = self.fetched.get(&format!("profile:{user}"))?;
        let side = banner_side(super::media_image::pixel_ratio());
        let (key, _) = banner_source_at(user, guild, body, side)?;
        self.images.get(&key).cloned().or_else(|| {
            // Keep showing a previously fetched 1x/HiDPI variant while moving across monitors.
            let fallback = if side == 600 { 1024 } else { 600 };
            let (fb_key, _) = banner_source_at(user, guild, body, fallback)?;
            self.images.get(&fb_key).cloned()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn banners_use_only_the_matching_guild_override_and_fall_back_to_global() {
        let mut body = json!({"user_profile":{"banner":"global"},
            "guild_member_profile":{"guild_id":"9", "banner":"server"}});
        assert_eq!(
            banner_source_at(3, Some(9), &body, 600).unwrap().1,
            "https://cdn.discordapp.com/guilds/9/users/3/banners/server.png?size=600"
        );
        let global = "https://cdn.discordapp.com/banners/3/global.png?size=600";
        assert_eq!(banner_source_at(3, Some(10), &body, 600).unwrap().1, global);
        assert_eq!(banner_source_at(3, None, &body, 600).unwrap().1, global);
        body["guild_member_profile"]["banner"] = Value::Null;
        assert_eq!(banner_source_at(3, Some(9), &body, 600).unwrap().1, global);
        body["user_profile"]["banner"] = Value::Null;
        assert!(banner_source_at(3, Some(9), &body, 600).is_none());
        assert_eq!(banner_side(1.0), 600);
        assert_eq!(banner_side(1.25), 1024);
        assert_eq!(banner_side(2.0), 1024);
    }
}
