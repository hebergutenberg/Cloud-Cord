//! FullVCPFP (Equicord `src/equicordplugins/fullVcPfp`, GPL-3.0-or-later): a call tile without video shows the person's
//! avatar filling the tile (`background: center / contain`, no rounding, the 80px circle hidden), at 1024px, the
//! server avatar first (`getUserAvatarUrl(user, guildId, isSpeaking, 1024)`). Not part of the pinned client.

use super::super::Root;
use dc_state::{Id, User};
use gpui::{AnyElement, IntoElement, ParentElement, Styled, div, img, px};

/// `getUserAvatarUrl`'s address at 1024px: the server avatar in `guild` when the member has one, else the account's.
pub(super) fn full_avatar_url(user: &User, guild_avatar: Option<(Id, &str)>) -> Option<String> {
    match guild_avatar {
        Some((guild, hash)) => Some(format!(
            "https://cdn.discordapp.com/guilds/{guild}/users/{}/avatars/{hash}.webp?size=1024",
            user.id
        )),
        None => user.avatar.as_deref().map(|hash| {
            format!(
                "https://cdn.discordapp.com/avatars/{}/{hash}.webp?size=1024",
                user.id
            )
        }),
    }
}

/// `full_vc_avatar_in`: looks up and demands the full-tile avatar from `images`, returning `None` while still loading.
pub(in crate::ui) fn full_vc_avatar_in(
    images: &super::super::image_retry::Images,
    user: &User,
    guild_avatar: Option<(Id, &str)>,
    tile: (f32, f32),
) -> Option<AnyElement> {
    let url = full_avatar_url(user, guild_avatar)?;
    let key = format!("avatar-full:{url}");
    let Some(picture) = images.get(&key).cloned() else {
        // Request on demand and return None so the circular avatar stays visible while loading.
        images.want(key, url);
        return None;
    };
    Some(
        div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            // `center / contain` of a square picture: the tile's shorter side.
            .child(img(picture).size(px(tile.0.min(tile.1))))
            .into_any_element(),
    )
}

impl Root {
    /// The full-tile avatar of `user` in `guild`'s call, or `None` with the plugin off (or while still loading).
    pub(in crate::ui) fn full_vc_avatar(
        &self,
        user: &User,
        guild: Option<Id>,
        tile: (f32, f32),
    ) -> Option<AnyElement> {
        if crate::plugins::bypassed() || !crate::plugin_on!("FullVCPFP") {
            return None;
        }
        let member_hash = guild.and_then(|guild| {
            self.stores
                .members
                .get(guild, user.id)?
                .avatar
                .clone()
                .map(|hash| (guild, hash))
        });
        full_vc_avatar_in(
            &self.images,
            user,
            member_hash
                .as_ref()
                .map(|(guild, hash)| (*guild, hash.as_str())),
            tile,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_server_avatar_comes_first_at_1024() {
        let user = User {
            id: 7,
            avatar: Some("abc".to_owned()),
            ..User::default()
        };
        assert_eq!(
            full_avatar_url(&user, None).as_deref(),
            Some("https://cdn.discordapp.com/avatars/7/abc.webp?size=1024")
        );
        assert_eq!(
            full_avatar_url(&user, Some((5, "def"))).as_deref(),
            Some("https://cdn.discordapp.com/guilds/5/users/7/avatars/def.webp?size=1024")
        );
        assert_eq!(full_avatar_url(&User::default(), None), None);
    }

    #[test]
    fn full_vc_avatar_returns_none_and_queues_want_while_unloaded() {
        let images = super::super::super::image_retry::Images::default();
        let user = User {
            id: 77,
            avatar: Some("avhash".to_owned()),
            ..User::default()
        };
        assert!(full_vc_avatar_in(&images, &user, None, (200., 200.)).is_none());
        let wants = images.take_wants();
        assert_eq!(
            wants,
            vec![(
                "avatar-full:https://cdn.discordapp.com/avatars/77/avhash.webp?size=1024"
                    .to_owned(),
                "https://cdn.discordapp.com/avatars/77/avhash.webp?size=1024".to_owned()
            )]
        );
    }
}
