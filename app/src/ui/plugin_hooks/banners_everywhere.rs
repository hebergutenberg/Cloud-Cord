//! BannersEverywhere (`src/equicordplugins/bannersEverywhere/index.tsx`, GPL-3.0-or-later):
//! renders profile / USRBG banners behind member list and DM list rows.

use super::super::Root;
use super::super::avatar_play::is_animated;
use super::super::profile_art::banner_source;
use crate::plugins::State;
use crate::plugins::banners_everywhere::{banner_url_for, should_show_banner};
use dc_state::{Id, User};
use gpui::{
    AnyElement, Context, IntoElement, ObjectFit, ParentElement, Styled, div, img,
    linear_color_stop, linear_gradient, prelude::*, px, rgba,
};
use serde_json::Value;

const ID: &str = "BannersEverywhere";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::ui) struct Config {
    pub animate: bool,
    pub prefer_nameplate: bool,
}

fn read_in(state: &State) -> Option<Config> {
    if !state.is_on(ID) {
        return None;
    }
    let animate = state.value(ID, "animate") == Value::Bool(true);
    let prefer_nameplate = state.value(ID, "preferNameplate") == Value::Bool(true);
    Some(Config {
        animate,
        prefer_nameplate,
    })
}

pub(in crate::ui) fn config() -> Option<Config> {
    if crate::plugins::bypassed() {
        return None;
    }
    crate::plugins::with(read_in)
}

impl Root {
    fn resolved_row_banner(
        &self,
        user: &User,
        guild: Option<Id>,
        animate: bool,
    ) -> Option<(String, String)> {
        let body = self.fetched.get(&format!("profile:{}", user.id));
        if let Some(body) = body
            && let Some((key, raw_url)) = banner_source(user.id, guild, body)
        {
            if animate
                && let Some((live_key, live_url)) =
                    super::super::profile_art::live_banner_source(user.id, guild, body, 300)
            {
                return Some((live_key, live_url));
            }
            let url = banner_url_for(&raw_url, animate);
            let _ = key;
            return Some((format!("banners-everywhere:{url}"), url));
        }
        let usrbg = super::usrbg_banner(user.id, false)?;
        let url = banner_url_for(&usrbg, animate);
        Some((format!("banners-everywhere:{url}"), url))
    }

    pub(in crate::ui) fn banners_everywhere_suppresses_nameplate(
        &self,
        user: &User,
        guild: Option<Id>,
    ) -> bool {
        let Some(cfg) = config() else {
            return false;
        };
        if cfg.prefer_nameplate {
            return false;
        }
        self.resolved_row_banner(user, guild, cfg.animate).is_some()
    }

    /// Background banner layer for a member list or DM list row.
    pub(in crate::ui) fn banners_everywhere_layer(
        &self,
        user: &User,
        guild: Option<Id>,
        hovered: bool,
        selected: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let cfg = config()?;
        let (key, url) = self.resolved_row_banner(user, guild, cfg.animate)?;
        let has_nameplate = user.nameplate.is_some() && !super::declutter::hides_nameplate();
        if !should_show_banner(true, has_nameplate, cfg.prefer_nameplate) {
            return None;
        }
        let image = self.images.get(&key).cloned();
        if image.is_none() {
            self.want_image(key, url.clone(), cx);
        }
        let animated = cfg.animate && is_animated(&url);
        let overlay_alpha: u32 = if selected || hovered { 0x66 } else { 0x99 };
        let left_fade = rgba((overlay_alpha + 0x20).min(0xe8));
        let right_fade = rgba(overlay_alpha / 2);
        Some(
            div()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .overflow_hidden()
                .rounded(px(8.))
                .children(image.map(|pic| {
                    let _ = animated;
                    img(pic)
                        .size_full()
                        .object_fit(ObjectFit::Cover)
                        .opacity(if hovered || selected { 0.85 } else { 0.65 })
                }))
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full()
                        .bg(linear_gradient(
                            90.,
                            linear_color_stop(left_fade, 0.),
                            linear_color_stop(right_fade, 1.),
                        )),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn off_state_and_switches_follow_banners_everywhere() {
        let mut state = State::default();
        assert_eq!(read_in(&state), None);
        state.set_enabled(ID, true);
        assert_eq!(
            read_in(&state),
            Some(Config {
                animate: false,
                prefer_nameplate: false,
            })
        );
        state.set_value(ID, "animate", &json!(true));
        state.set_value(ID, "preferNameplate", &json!(true));
        assert_eq!(
            read_in(&state),
            Some(Config {
                animate: true,
                prefer_nameplate: true,
            })
        );
    }
}
