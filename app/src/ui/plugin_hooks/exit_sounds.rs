//! ExitSounds (`src/equicordplugins/exitSounds/index.tsx`, GPL-3.0-or-later):
//! plays a configured soundboard sound when disconnecting from voice (unless deafened).

use super::super::Root;
use super::super::soundboard::Sound;
use crate::net::Request;
use crate::plugins::State;
use dc_state::Id;
use gpui::{Context, IntoElement, ParentElement, StatefulInteractiveElement, Styled, div, px};
use serde_json::{Value, json};
use std::time::Duration;

const ID: &str = "ExitSounds";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::ui) struct Config {
    pub sound_guild_id: String,
    pub sound_id: String,
}

fn read_in(state: &State) -> Option<Config> {
    if !state.is_on(ID) {
        return None;
    }
    let sound_guild_id = state
        .value(ID, "soundGuildId")
        .as_str()
        .map(str::trim)
        .unwrap_or("")
        .to_owned();
    let sound_id = state
        .value(ID, "soundId")
        .as_str()
        .map(str::trim)
        .unwrap_or("")
        .to_owned();
    Some(Config {
        sound_guild_id,
        sound_id,
    })
}

pub(in crate::ui) fn active_sound() -> Option<Config> {
    if crate::plugins::bypassed() {
        return None;
    }
    crate::plugins::with(read_in).filter(|cfg| !cfg.sound_id.is_empty())
}

impl Root {
    pub(in crate::ui) fn set_global_exit_sound(&mut self, sound: &Sound, cx: &mut Context<Self>) {
        let guild_id = if sound.guild == "0" {
            "0".to_owned()
        } else {
            sound.guild.clone()
        };
        crate::plugins::update(|state| {
            state.set_value(ID, "soundGuildId", &Value::String(guild_id));
            state.set_value(ID, "soundId", &Value::String(sound.id.clone()));
        });
        self.put_app_toast(
            format!("Set \"{}\" as global exit sound.", sound.name),
            true,
            cx,
        );
        cx.notify();
    }

    /// Plays the configured exit soundboard sound and returns whether a short grace delay
    /// should run before closing the gateway voice connection.
    pub(in crate::ui) fn exit_sounds_send_before_leave(
        &mut self,
        channel: Id,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(cfg) = active_sound() else {
            return false;
        };
        if self.self_deaf {
            return false;
        }
        let mut body = json!({ "sound_id": cfg.sound_id });
        if !cfg.sound_guild_id.is_empty() && cfg.sound_guild_id != "0" {
            if let Ok(gid) = cfg.sound_guild_id.parse::<u64>() {
                body["source_guild_id"] = json!(gid);
            } else {
                body["source_guild_id"] = json!(cfg.sound_guild_id);
            }
        }
        let _ = self.requests.send(Request::Rest {
            key: None,
            method: reqwest::Method::POST,
            route: format!("/channels/{channel}/send-soundboard-sound"),
            body: Some(body),
        });
        // Play locally at configured soundboard volume too if the clip is cached.
        if let Some(sound) = self
            .soundboard
            .defaults
            .iter()
            .chain(self.soundboard.guilds.values().flatten())
            .find(|s| s.id == cfg.sound_id)
            .cloned()
        {
            let me = self.stores.current_user.as_ref().map(|u| u.id);
            self.soundboard_play(&sound.id, sound.volume, me, 1.);
            let _ = cx;
        }
        true
    }

    pub(in crate::ui) fn finish_leave_after_exit_sound(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(750))
                .await;
            let _ = this.update(cx, |this, cx| {
                this.finish_leave_voice(cx);
            });
        })
        .detach();
    }

    pub(in crate::ui) fn exit_sounds_settings(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let cfg = crate::plugins::with(|s| Config {
            sound_guild_id: s
                .value(ID, "soundGuildId")
                .as_str()
                .unwrap_or("")
                .to_owned(),
            sound_id: s.value(ID, "soundId").as_str().unwrap_or("").to_owned(),
        });
        let label = if cfg.sound_id.is_empty() {
            "No exit sound selected (right-click a soundboard sound to set one).".to_owned()
        } else {
            let name = self
                .soundboard
                .defaults
                .iter()
                .chain(self.soundboard.guilds.values().flatten())
                .find(|s| s.id == cfg.sound_id)
                .map(|s| s.name.clone())
                .unwrap_or_else(|| format!("Sound {}", cfg.sound_id));
            format!("Configured exit sound: {name}")
        };
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.))
            .child(
                div()
                    .text_size(px(13.))
                    .text_color(super::super::color("--text-muted"))
                    .child(label),
            )
            .children((!cfg.sound_id.is_empty()).then(|| {
                super::action_chip("exit-sound-clear", "Clear", false, false).on_click(cx.listener(
                    |_this, _, _, cx| {
                        crate::plugins::update(|state| {
                            state.set_value(ID, "soundGuildId", &Value::String(String::new()));
                            state.set_value(ID, "soundId", &Value::String(String::new()));
                        });
                        cx.notify();
                    },
                ))
            }))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_state_and_sound_config_follow_exit_sounds() {
        let mut state = State::default();
        assert_eq!(read_in(&state), None);
        state.set_enabled(ID, true);
        assert_eq!(
            read_in(&state),
            Some(Config {
                sound_guild_id: String::new(),
                sound_id: String::new(),
            })
        );
        state.set_value(ID, "soundGuildId", &json!("1234"));
        state.set_value(ID, "soundId", &json!("5678"));
        assert_eq!(
            read_in(&state),
            Some(Config {
                sound_guild_id: "1234".to_owned(),
                sound_id: "5678".to_owned(),
            })
        );
    }
}
