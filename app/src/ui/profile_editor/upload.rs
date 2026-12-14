//! The avatar and banner image upload of the profile editor. The official client opens the select image modal
//! (module 468450 `XD` lazy-loads module 685663), takes the file into the cropper (module 142630, `ui/image_crop.rs`),
//! then stores the cropped image as the pending change with its data URI. The limits are the official ones: a file
//! over `maxFileSizeBytes` (module 478644, 10 MiB), before or after cropping, is refused with the "Your files are too
//! powerful" error, and the avatar's description is the file name without its extension.
//! GAP: `Rh` of module 101058 writes the description as "{name}, added {dateTime}" (`DYil93`); the bare name is kept.

use super::save::Picked;
use crate::ui::Root;
use gpui::Context;
use std::sync::Arc;

/// `maxFileSizeBytes` of the upload modal (module 478644).
pub(super) const MAX_BYTES: usize = 0xa0_0000;

/// What is being uploaded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Target {
    Avatar,
    Banner,
}

/// A picture ready to be the pending change: the data URI the API takes and the decoded picture for the preview.
pub(super) struct Prepared {
    pub picked: Picked,
    pub image: Arc<gpui::Image>,
}

/// `maxSize` in the error text (`Hb` of module 453771 prints whole megabytes without decimals).
fn size_text(bytes: usize) -> String {
    if bytes >= 1024 * 1024 {
        let megabytes = bytes as f64 / (1024. * 1024.);
        if (megabytes - megabytes.round()).abs() < 0.005 {
            format!("{} MB", megabytes.round() as u64)
        } else {
            format!("{megabytes:.2} MB")
        }
    } else {
        format!("{:.2} KB", bytes as f64 / 1024.)
    }
}

/// The `q0rsrZ` error text with its sizes filled in, headed by the `/tGlcj` title.
pub(super) fn too_big(bytes: usize) -> String {
    format!(
        "Your files are too powerful. After cropping, this image is {}. The max file size is {}.",
        size_text(bytes),
        size_text(MAX_BYTES)
    )
}

/// The pending description: the file name without its extension; a banner without one is "Banner image" (`yiRnNO`).
fn description(stem: &str, target: Target) -> String {
    match target {
        Target::Banner if stem.is_empty() => dc_intl::t("yiRnNO").to_owned(),
        _ => stem.to_owned(),
    }
}

impl Root {
    /// `XD` of module 468450: the select image modal (module 685663) for the avatar or banner; its Upload Image tile
    /// takes a file and the cropper (module 142630) hands back the pending change (`profile_editor_cropped`).
    pub(super) fn profile_editor_pick_image(&mut self, target: Target, cx: &mut Context<Self>) {
        let purpose = match target {
            Target::Avatar => crate::ui::image_crop::Purpose::ProfileAvatar,
            Target::Banner => crate::ui::image_crop::Purpose::ProfileBanner,
        };
        self.open_image_select(purpose, cx);
    }

    /// The file input's `maxFileSizeBytes` (10 MiB): a bigger file is refused with the "too powerful" error.
    pub(in crate::ui) fn profile_editor_too_big(
        &mut self,
        size: usize,
        cx: &mut Context<Self>,
    ) -> Option<String> {
        if size <= MAX_BYTES {
            return None;
        }
        let message = too_big(size);
        if let Some(open) = self.profile_editor.as_mut() {
            open.error = Some(message.clone());
        }
        cx.notify();
        Some(message)
    }

    /// `onComplete` of module 468450: the cropped picture becomes the pending change unless it is over 10 MiB after
    /// cropping (`q0rsrZ`, measured on the data URI's bytes by `EW`).
    pub(in crate::ui) fn profile_editor_cropped(
        &mut self,
        banner: bool,
        image_uri: String,
        image: Arc<gpui::Image>,
        stem: &str,
        avatar_id: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let target = if banner {
            Target::Banner
        } else {
            Target::Avatar
        };
        let bytes = image.bytes().len();
        let result = if bytes > MAX_BYTES {
            Err(too_big(bytes))
        } else {
            Ok(Prepared {
                picked: Picked {
                    image_uri,
                    description: Some(description(stem, target)),
                    avatar_id: (!banner).then_some(avatar_id).flatten(),
                },
                image,
            })
        };
        self.profile_editor_set_image(target, result, cx);
    }

    /// Applies a prepared picture, or shows why it was refused.
    pub(super) fn profile_editor_set_image(
        &mut self,
        target: Target,
        result: Result<Prepared, String>,
        cx: &mut Context<Self>,
    ) {
        let Some(open) = self.profile_editor.as_mut() else {
            return;
        };
        let mut pending_note: Option<(&'static str, String, String)> = None;
        let guild_key = open.guild.map(|id| id.to_string()).unwrap_or_default();
        match result {
            Ok(prepared) => {
                open.error = None;
                let uri_copy = prepared.picked.image_uri.clone();
                match target {
                    Target::Avatar => {
                        open.pending.avatar = Some(Some(prepared.picked));
                        open.avatar_image = Some(prepared.image);
                        pending_note = Some(("AVATAR", guild_key, uri_copy));
                    }
                    Target::Banner => {
                        open.pending.banner = Some(Some(prepared.picked));
                        open.banner_image = Some(prepared.image);
                        pending_note = Some(("BANNER", guild_key, uri_copy));
                    }
                }
            }
            Err(message) => open.error = Some(message),
        }
        if let Some((kind_str, guild_key, uri)) = pending_note {
            self.better_image_editor_note_pending(kind_str, &guild_key, Some(&uri));
        }
        cx.notify();
    }

    /// The avatar the editor draws: the pending picture, else the account's own.
    pub(super) fn profile_editor_avatar_image(
        &self,
        user: &dc_state::User,
    ) -> Option<Arc<gpui::Image>> {
        if let Some(image) = self
            .profile_editor
            .as_ref()
            .and_then(|open| open.avatar_image.clone())
        {
            return Some(image);
        }
        self.images
            .get(&self.profile_editor_avatar_source(user).0)
            .cloned()
    }

    /// The avatar's key and address once the pending change is applied: a removed avatar is the default one, or the
    /// main profile's for a server profile (`rM(null, ...)` of module 468450).
    pub(super) fn profile_editor_avatar_source(&self, user: &dc_state::User) -> (String, String) {
        let removed = self
            .profile_editor
            .as_ref()
            .is_some_and(|open| matches!(open.pending.avatar, Some(None)));
        let in_guild = self
            .profile_editor
            .as_ref()
            .is_some_and(|open| open.guild.is_some());
        if removed && !in_guild {
            let mut plain = user.clone();
            plain.avatar = None;
            return crate::ui::avatar_source(&plain);
        }
        crate::ui::avatar_source(user)
    }

    /// The avatar tile's delete button (module 487233 `C`): shown while there is an avatar to drop (`z5` of module
    /// 919395: the pending one once changed, else the current one); `Some(true)` is Reset (a server profile whose
    /// main profile has an avatar), `Some(false)` is Remove.
    pub(super) fn profile_editor_avatar_affordance(&self) -> Option<bool> {
        let open = self.profile_editor.as_ref()?;
        let me = self.stores.current_user.as_ref()?;
        let current = match open.guild {
            Some(guild) => self
                .stores
                .members
                .get(guild, me.id)
                .and_then(|member| member.avatar.clone()),
            None => me.avatar.clone(),
        };
        let shown = avatar_affordance_shown(
            open.pending.avatar.as_ref().map(Option::is_some),
            current.is_some(),
        );
        shown.then_some(open.guild.is_some() && me.avatar.is_some())
    }

    /// The delete button's click: the pending avatar becomes none (`rM(null, ...)`).
    pub(super) fn profile_editor_drop_avatar(&mut self, cx: &mut Context<Self>) {
        let mut drop_guild_key = None;
        if let Some(open) = self.profile_editor.as_mut() {
            open.pending.avatar = Some(None);
            open.avatar_image = None;
            drop_guild_key = Some(open.guild.map(|id| id.to_string()).unwrap_or_default());
        }
        if let Some(guild_key) = drop_guild_key {
            self.better_image_editor_note_pending("AVATAR", &guild_key, None);
        }
        let user = self.profile_editor_user();
        let (key, url) = self.profile_editor_avatar_source(&user);
        self.request_image(key, url);
        cx.notify();
    }

    /// The avatar decoration tile's delete/reset button (module 999618 on 930349):
    /// `Some(true)` = Reset to Default (`pJsnPf`, `wgIPss`, per-server profile whose main profile
    /// has a decoration); `Some(false)` = Remove (`2U4Bga`, `N86XcP`); `None` = empty / nothing to drop.
    pub(super) fn profile_editor_decoration_affordance(&self) -> Option<bool> {
        let open = self.profile_editor.as_ref()?;
        let me = self.stores.current_user.as_ref()?;
        let has_guild_saved = open.guild.is_some_and(|guild_id| {
            self.stores
                .members
                .get(guild_id, me.id)
                .and_then(|member| member.avatar_decoration.as_ref())
                .is_some()
        });
        let has_saved = me.avatar_decoration.is_some() || has_guild_saved;
        let shown = match open.pending.avatar_decoration.as_ref() {
            Some(Some(_)) => true,
            Some(None) => false,
            None => has_saved,
        };
        let has_main_fallback = open.guild.is_some() && me.avatar_decoration.is_some();
        shown.then_some(has_main_fallback)
    }

    /// Removes or resets the avatar decoration on the open profile (module 999618).
    pub(super) fn profile_editor_drop_decoration(&mut self, cx: &mut Context<Self>) {
        let has_saved = self.stores.current_user.as_ref().is_some_and(|me| {
            let guild_saved = self
                .profile_editor
                .as_ref()
                .and_then(|open| open.guild)
                .is_some_and(|guild_id| {
                    self.stores
                        .members
                        .get(guild_id, me.id)
                        .and_then(|member| member.avatar_decoration.as_ref())
                        .is_some()
                });
            me.avatar_decoration.is_some() || guild_saved
        });
        if let Some(open) = self.profile_editor.as_mut() {
            open.pending.avatar_decoration = if has_saved { Some(None) } else { None };
        }
        cx.notify();
    }
}

/// `z5` of module 919395: with no pending change the current avatar decides, else the pending one.
pub(super) fn avatar_affordance_shown(pending: Option<bool>, current: bool) -> bool {
    pending.unwrap_or(current)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_avatar_delete_button_follows_the_pending_avatar_first() {
        assert!(avatar_affordance_shown(None, true));
        assert!(!avatar_affordance_shown(None, false));
        assert!(avatar_affordance_shown(Some(true), false));
        assert!(!avatar_affordance_shown(Some(false), true));
    }

    #[test]
    fn the_description_is_the_file_name_and_a_nameless_banner_is_banner_image() {
        assert_eq!(description("my face", Target::Avatar), "my face");
        assert_eq!(description("", Target::Avatar), "");
        assert_eq!(description("", Target::Banner), "Banner image");
    }

    #[test]
    fn a_file_over_ten_megabytes_is_refused_with_the_official_text() {
        let message = too_big(MAX_BYTES + 1);
        assert!(message.starts_with("Your files are too powerful."));
        assert!(message.ends_with("The max file size is 10 MB."));
        assert_eq!(size_text(1536), "1.50 KB");
    }
}
