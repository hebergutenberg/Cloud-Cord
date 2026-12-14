//! DiscordDevBanner (`src/equicordplugins/discordDevBanner`, GPL-3.0-or-later):
//! renders a slim developer build banner across the top of the window using the configured format template.

use super::super::{Root, color, icon};
use crate::plugins::State;
use crate::plugins::discord_dev_banner::{BannerContext, BannerPart, format_banner_parts};
use gpui::{AnyElement, FontWeight, IntoElement, div, prelude::*, px};
use serde_json::Value;

const ID: &str = "DiscordDevBanner";

pub(super) fn format_in(state: &State) -> Option<String> {
    if !state.is_on(ID) {
        return None;
    }
    let fmt = match state.value(ID, "format") {
        Value::String(s) => s,
        _ => "{equicordIcon} Equicord {equicordVersion} ({equicordHash})".to_owned(),
    };
    Some(fmt)
}

pub(in crate::ui) fn banner_lines() -> Option<Vec<Vec<BannerPart>>> {
    if crate::plugins::bypassed() {
        return None;
    }
    let fmt = crate::plugins::with(format_in)?;
    let ctx = BannerContext {
        build_channel: "Stable",
        build_number: "9267",
        build_hash: "1.0.9267",
        client_version: env!("CARGO_PKG_VERSION"),
        client_hash: option_env!("CARGO_PKG_VERSION").unwrap_or("native"),
        platform: std::env::consts::OS,
        client_name: "cloudcord",
    };
    let parts = format_banner_parts(&fmt, &ctx);
    let mut lines = vec![Vec::new()];
    for part in parts {
        match part {
            BannerPart::Newline => lines.push(Vec::new()),
            other => {
                if let Some(last) = lines.last_mut() {
                    last.push(other);
                }
            }
        }
    }
    Some(lines)
}

fn banner_icon(name: &str) -> AnyElement {
    let asset = match name {
        "equicord" | "devbanner" | "client" => "plugin_platform_vencord",
        "discord" | "electron" | "chromium" => "plugin_cog",
        _ => "plugin_cog",
    };
    icon(asset, 14., "--text-strong").into_any_element()
}

impl Root {
    /// Slim top developer banner (`DiscordDevBanner`), when enabled.
    pub(in crate::ui) fn discord_dev_banner(&self) -> Option<AnyElement> {
        let lines = banner_lines()?;
        Some(
            div()
                .id("plugin-discord-dev-banner")
                .flex_none()
                .w_full()
                .py(px(4.))
                .px(px(12.))
                .bg(color("--brand-500"))
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(2.))
                .children(lines.into_iter().map(|line| {
                    div()
                        .flex()
                        .items_center()
                        .justify_center()
                        .gap(px(4.))
                        .text_size(px(12.))
                        .line_height(px(16.))
                        .font_weight(FontWeight(600.))
                        .text_color(color("--white"))
                        .children(line.into_iter().map(|part| match part {
                            BannerPart::Icon(name) => banner_icon(name),
                            BannerPart::Text(text) => div().child(text).into_any_element(),
                            BannerPart::Newline => div().into_any_element(),
                        }))
                }))
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn off_state_and_format_setting_control_banner() {
        let mut state = State::default();
        assert_eq!(format_in(&state), None);
        state.set_enabled(ID, true);
        assert!(format_in(&state).is_some());
        state.set_value(ID, "format", &json!("{buildChannel} {buildNumber}"));
        assert_eq!(
            format_in(&state).as_deref(),
            Some("{buildChannel} {buildNumber}")
        );
    }
}
