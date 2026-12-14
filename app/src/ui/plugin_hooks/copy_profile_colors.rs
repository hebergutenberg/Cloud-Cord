//! CopyProfileColors (`src/equicordplugins/copyProfileColors/index.tsx`): copies primary and
//! secondary Nitro profile theme colors from user context menus.

use super::super::Root;
use super::super::context_menu::{Act, Entry, Row, Target};
use crate::net::Request;
use crate::plugins::{self, State};
use dc_state::Id;
use gpui::{ClipboardItem, Context};
use serde_json::Value;

const ID: &str = "CopyProfileColors";
const FETCH_PREFIX: &str = "copy-profile-colors:";

pub(in crate::ui) fn active_in(state: &State) -> bool {
    !plugins::bypassed() && state.is_on(ID)
}

pub(in crate::ui) fn active() -> bool {
    plugins::with(active_in)
}

pub(in crate::ui) fn format_theme_colors(profile: &Value) -> Option<String> {
    let colors = profile["theme_colors"].as_array()?;
    if colors.len() < 2 {
        return None;
    }
    let primary = colors[0].as_u64()? & 0x00FF_FFFF;
    let secondary = colors[1].as_u64()? & 0x00FF_FFFF;
    Some(format!(
        "Primary-color #{primary:06x}, Secondary-Color #{secondary:06x}"
    ))
}

pub(in crate::ui) fn extract_profile_colors(body: &Value, guild: Option<Id>) -> Option<String> {
    if let Some(guild) = guild {
        let gp = &body["guild_member_profile"];
        if let Some(gid) = gp["guild_id"].as_str().and_then(|s| s.parse::<Id>().ok())
            && gid != guild
        {
            return None;
        }
        return format_theme_colors(gp);
    }
    format_theme_colors(&body["user_profile"]).or_else(|| format_theme_colors(&body["user"]))
}

impl Root {
    fn copy_profile_colors_target(&self, target: Target) -> Option<(Id, Option<Id>)> {
        match target {
            Target::User { user, guild } | Target::OverlayUser { user, guild, .. } => {
                Some((user, guild.or(self.guild)))
            }
            Target::Dm(channel) => self.dm_user(channel).map(|user| (user, self.guild)),
            Target::EditProfileMenu(guild) => self
                .stores
                .current_user
                .as_ref()
                .map(|u| (u.id, Some(guild))),
            _ => None,
        }
    }

    pub(in crate::ui) fn with_copy_profile_colors_rows(
        &self,
        mut items: Vec<Entry>,
        target: Target,
    ) -> Vec<Entry> {
        if !active() {
            return items;
        }
        let Some((user, guild)) = self.copy_profile_colors_target(target) else {
            return items;
        };
        items.push(Entry::Row(Row::new(
            Act::PluginCopyProfileColors,
            "Copy Profile Colors",
        )));
        let has_guild_colors = guild.is_some_and(|gid| {
            self.fetched
                .get(&format!("profile:{user}"))
                .and_then(|body| extract_profile_colors(body, Some(gid)))
                .is_some()
        });
        if has_guild_colors {
            items.push(Entry::Row(Row::new(
                Act::PluginCopyServerProfileColors,
                "Copy Server Profile Colors",
            )));
        }
        items
    }

    pub(in crate::ui) fn copy_profile_colors_action(
        &mut self,
        target: Target,
        server_profile: bool,
        cx: &mut Context<Self>,
    ) {
        let Some((user, guild)) = self.copy_profile_colors_target(target) else {
            return;
        };
        let guild_filter = if server_profile { guild } else { None };
        if let Some(body) = self.fetched.get(&format!("profile:{user}")) {
            match extract_profile_colors(body, guild_filter) {
                Some(formatted) => {
                    cx.write_to_clipboard(ClipboardItem::new_string(formatted));
                    self.show_success_toast("Profile colors copied to clipboard!".to_owned(), cx);
                }
                None => {
                    self.put_app_toast("No profile colors found!".to_owned(), false, cx);
                }
            }
            return;
        }
        let key = format!(
            "{FETCH_PREFIX}{user}:{}",
            guild_filter.map_or_else(String::new, |g| g.to_string())
        );
        let route = match guild_filter {
            Some(gid) => format!("/users/{user}/profile?type=popout&guild_id={gid}"),
            None => format!("/users/{user}/profile?type=popout"),
        };
        let _ = self.requests.send(Request::Fetch { key, route });
    }

    pub(in crate::ui) fn copy_profile_colors_fetched(
        &mut self,
        key: &str,
        body: &Value,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(rest) = key.strip_prefix(FETCH_PREFIX) else {
            return false;
        };
        let mut parts = rest.splitn(2, ':');
        let Some(user_id) = parts.next().and_then(|s| s.parse::<Id>().ok()) else {
            return true;
        };
        let guild_id = parts
            .next()
            .filter(|s| !s.is_empty())
            .and_then(|s| s.parse::<Id>().ok());
        self.fetched
            .insert(format!("profile:{user_id}"), body.clone());
        match extract_profile_colors(body, guild_id) {
            Some(formatted) => {
                cx.write_to_clipboard(ClipboardItem::new_string(formatted));
                self.show_success_toast("Profile colors copied to clipboard!".to_owned(), cx);
            }
            None => {
                self.put_app_toast("No profile colors found!".to_owned(), false, cx);
            }
        }
        cx.notify();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::plugin_hooks::tests::with_on;
    use serde_json::json;

    #[test]
    fn off_state_and_hex_color_formatting_match_original() {
        assert!(!active_in(&State::default()));
        assert!(active_in(&with_on(ID)));

        let body = json!({
            "user_profile": {"theme_colors": [0x0A1B2C, 0xFF00AA]},
            "guild_member_profile": {"guild_id": "42", "theme_colors": [0x010203, 0xABCDEF]}
        });
        assert_eq!(
            extract_profile_colors(&body, None).as_deref(),
            Some("Primary-color #0a1b2c, Secondary-Color #ff00aa")
        );
        assert_eq!(
            extract_profile_colors(&body, Some(42)).as_deref(),
            Some("Primary-color #010203, Secondary-Color #abcdef")
        );
        assert!(extract_profile_colors(&body, Some(99)).is_none());
    }
}
