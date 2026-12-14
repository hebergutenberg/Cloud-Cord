//! VoiceButtons (`src/equicordplugins/voiceButtons`, GPL-3.0-or-later):
//! renders quick DM, mute, and deafen buttons on each participant row in the voice list.

use super::super::tooltip::{Body, Side, Tip};
use super::super::{Root, color, icon};
use crate::plugins::State;
use dc_state::{Id, User, permissions};
use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, px,
};
use serde_json::{Value, json};

const ID: &str = "VoiceButtons";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::ui) enum SelfButtonMode {
    Display,
    Hide,
    Disable,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::ui) enum NameMode {
    Both,
    Global,
    Username,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::ui) enum ButtonPosition {
    Left,
    Right,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::ui) struct Settings {
    pub show_chat: bool,
    pub show_mute: bool,
    pub show_deafen: bool,
    pub mute_soundboard: bool,
    pub disable_video: bool,
    pub use_server: bool,
    pub server_self: bool,
    pub show_buttons_self: SelfButtonMode,
    pub which_name: NameMode,
    pub position: ButtonPosition,
}

pub(super) fn read_in(state: &State) -> Option<Settings> {
    if !state.is_on(ID) {
        return None;
    }
    let flag = |k| state.value(ID, k) == Value::Bool(true);
    let self_mode = match state.value(ID, "showButtonsSelf").as_str() {
        Some("hide") => SelfButtonMode::Hide,
        Some("disable") => SelfButtonMode::Disable,
        _ => SelfButtonMode::Display,
    };
    let name_mode = match state.value(ID, "whichNameToShow").as_str() {
        Some("global") => NameMode::Global,
        Some("username") => NameMode::Username,
        _ => NameMode::Both,
    };
    let pos = match state.value(ID, "buttonPosition").as_str() {
        Some("right") => ButtonPosition::Right,
        _ => ButtonPosition::Left,
    };
    Some(Settings {
        show_chat: flag("showChatButton"),
        show_mute: flag("showMuteButton"),
        show_deafen: flag("showDeafenButton"),
        mute_soundboard: flag("muteSoundboard"),
        disable_video: flag("disableVideo"),
        use_server: flag("useServer"),
        server_self: flag("serverSelf"),
        show_buttons_self: self_mode,
        which_name: name_mode,
        position: pos,
    })
}

pub(in crate::ui) fn current() -> Option<Settings> {
    if crate::plugins::bypassed() {
        return None;
    }
    crate::plugins::with(read_in)
}

pub(super) fn format_user_label(user: &User, mode: NameMode) -> String {
    match mode {
        NameMode::Global => user.display_name().to_owned(),
        NameMode::Username => user.username.clone(),
        NameMode::Both => {
            let display = user.display_name();
            if display != user.username {
                format!("{display} ({})", user.username)
            } else {
                user.username.clone()
            }
        }
    }
}

impl Root {
    pub(in crate::ui) fn voice_member_buttons(
        &self,
        guild_id: Id,
        channel_id: Id,
        user: &User,
        voice_state: &dc_state::VoiceState,
        target_pos: ButtonPosition,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let cfg = current()?;
        if cfg.position != target_pos {
            return None;
        }
        let user_id = user.id;
        let is_self = self
            .stores
            .current_user
            .as_ref()
            .is_some_and(|me| me.id == user_id);
        if is_self && cfg.show_buttons_self == SelfButtonMode::Hide {
            return None;
        }
        let disabled = is_self && cfg.show_buttons_self == SelfButtonMode::Disable;
        let label = format_user_label(user, cfg.which_name);
        let channel = self
            .stores
            .guild(guild_id)
            .and_then(|g| g.channels.iter().find(|c| c.id == channel_id));
        let can_server_mute = cfg.use_server
            && guild_id != 0
            && self.my_permission(guild_id, channel, permissions::MUTE_MEMBERS);
        let can_server_deafen = cfg.use_server
            && guild_id != 0
            && self.my_permission(guild_id, channel, permissions::DEAFEN_MEMBERS);
        let use_server_mute = can_server_mute && (!is_self || cfg.server_self);
        let use_server_deafen = can_server_deafen && (!is_self || cfg.server_self);

        let local_muted = self.context.mix.get(&user_id).is_some_and(|mix| mix.1);
        let effective_mute = if use_server_mute {
            voice_state.mute
        } else if is_self {
            self.engine_mute()
        } else {
            local_muted
        };
        let soundboard_muted = self.context.soundboard_muted.contains(&user_id);
        let video_disabled = super::super::call_menus::video_disabled(user_id);
        let effective_deaf = if use_server_deafen {
            voice_state.deaf
        } else if is_self {
            self.self_deaf
        } else {
            local_muted && soundboard_muted && video_disabled
        };

        let mut row = div().flex().flex_none().items_center().gap(px(2.));
        let mut added = false;

        if cfg.show_chat {
            added = true;
            let btn = div()
                .id(SharedString::from(format!(
                    "vb-chat-{channel_id}-{user_id}"
                )))
                .size(px(20.))
                .rounded(px(4.))
                .flex()
                .items_center()
                .justify_center()
                .when(!disabled, |el| {
                    el.cursor_pointer()
                        .hover(|s| s.bg(color("--background-mod-subtle")))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.open_dm_with(user_id, cx);
                        }))
                })
                .when(disabled, |el| el.opacity(0.45))
                .child(icon("chat_bubble", 14., "--channels-default"));
            let chat_tip = if is_self {
                "Open your Saved Messages".to_owned()
            } else {
                format!("Open DM with {label}")
            };
            row = row.child(self.with_tip(
                format!("vb-chat-tip-{channel_id}-{user_id}"),
                Tip::body(Body::Text(chat_tip.into()), Side::Top),
                btn,
                cx,
            ));
        }

        if cfg.show_mute {
            added = true;
            let action = if effective_mute {
                if use_server_mute {
                    "Unserver Mute"
                } else {
                    "Unmute"
                }
            } else if use_server_mute {
                "Server Mute"
            } else {
                "Mute"
            };
            let tip = format!("{action} {}", if is_self { "yourself" } else { &label });
            let tint = if effective_mute {
                "--status-danger"
            } else {
                "--channels-default"
            };
            let svg_name = if effective_mute {
                "mic_muted"
            } else {
                "voice_mute"
            };
            let next_server_mute = !voice_state.mute;
            let btn = div()
                .id(SharedString::from(format!(
                    "vb-mute-{channel_id}-{user_id}"
                )))
                .size(px(20.))
                .rounded(px(4.))
                .flex()
                .items_center()
                .justify_center()
                .when(!disabled, |el| {
                    el.cursor_pointer()
                        .hover(|s| s.bg(color("--background-mod-subtle")))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            if use_server_mute {
                                let req = super::super::member_actions::member_patch(
                                    guild_id,
                                    user_id,
                                    "mute",
                                    json!(next_server_mute),
                                );
                                let _ = this.requests.send(req);
                            } else if is_self {
                                this.toggle_self_mute(cx);
                            } else {
                                let (vol, muted) = this
                                    .context
                                    .mix
                                    .get(&user_id)
                                    .copied()
                                    .unwrap_or((1., false));
                                this.set_user_mix(user_id, vol, !muted);
                                cx.notify();
                            }
                        }))
                })
                .when(disabled, |el| el.opacity(0.45))
                .child(icon(svg_name, 14., tint));
            row = row.child(self.with_tip(
                format!("vb-mute-tip-{channel_id}-{user_id}"),
                Tip::body(Body::Text(tip.into()), Side::Top),
                btn,
                cx,
            ));
        }

        if cfg.show_deafen {
            added = true;
            let action = if effective_deaf {
                if use_server_deafen {
                    "Unserver Deafen"
                } else {
                    "Undeafen"
                }
            } else if use_server_deafen {
                "Server Deafen"
            } else {
                "Deafen"
            };
            let tip = format!("{action} {}", if is_self { "yourself" } else { &label });
            let tint = if effective_deaf {
                "--status-danger"
            } else {
                "--channels-default"
            };
            let svg_name = if effective_deaf {
                "headphones_deafened"
            } else {
                "headphones"
            };
            let next_server_deaf = !voice_state.deaf;
            let mute_soundboard = cfg.mute_soundboard;
            let disable_video = cfg.disable_video;
            let btn = div()
                .id(SharedString::from(format!(
                    "vb-deaf-{channel_id}-{user_id}"
                )))
                .size(px(20.))
                .rounded(px(4.))
                .flex()
                .items_center()
                .justify_center()
                .when(!disabled, |el| {
                    el.cursor_pointer()
                        .hover(|s| s.bg(color("--background-mod-subtle")))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            if use_server_deafen {
                                let req = super::super::member_actions::member_patch(
                                    guild_id,
                                    user_id,
                                    "deaf",
                                    json!(next_server_deaf),
                                );
                                let _ = this.requests.send(req);
                            } else if is_self {
                                this.toggle_self_deaf(cx);
                            } else {
                                let (vol, muted) = this
                                    .context
                                    .mix
                                    .get(&user_id)
                                    .copied()
                                    .unwrap_or((1., false));
                                let deaf = !muted;
                                this.set_user_mix(user_id, vol, deaf);
                                if mute_soundboard {
                                    if deaf {
                                        this.context.soundboard_muted.insert(user_id);
                                    } else {
                                        this.context.soundboard_muted.remove(&user_id);
                                    }
                                    this.soundboard_mute_changed(user_id);
                                }
                                if disable_video {
                                    super::super::call_menus::set_video_disabled(user_id, deaf);
                                }
                                cx.notify();
                            }
                        }))
                })
                .when(disabled, |el| el.opacity(0.45))
                .child(icon(svg_name, 14., tint));
            row = row.child(self.with_tip(
                format!("vb-deaf-tip-{channel_id}-{user_id}"),
                Tip::body(Body::Text(tip.into()), Side::Top),
                btn,
                cx,
            ));
        }

        added.then(|| row.into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_state_and_settings_follow_voice_buttons() {
        assert_eq!(read_in(&State::default()), None);
        let mut state = State::default();
        state.set_enabled(ID, true);
        let s = read_in(&state).expect("defaults");
        assert!(s.show_chat && s.show_mute && s.show_deafen);
        assert_eq!(s.position, ButtonPosition::Left);
        assert_eq!(s.show_buttons_self, SelfButtonMode::Display);
        assert_eq!(s.which_name, NameMode::Both);
    }
}
