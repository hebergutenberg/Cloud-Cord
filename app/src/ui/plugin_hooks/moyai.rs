//! Moyai (`src/equicordplugins/moyai/index.ts`, GPL-3.0-or-later):
//! plays the Moyai sound effect when 🗿 is sent, reacted, or played via voice effect.

use super::super::Root;
use crate::plugins::State;
use crate::plugins::moyai::{count_moyais, is_moyai_emoji_name, sound_source};
use dc_state::Id;
use serde_json::Value;

const ID: &str = "Moyai";

#[derive(Clone, Debug, PartialEq)]
struct Config {
    volume: f32,
    quality: String,
    trigger_unfocused: bool,
    ignore_bots: bool,
    ignore_blocked: bool,
}

fn read_in(state: &State) -> Option<Config> {
    if !state.is_on(ID) {
        return None;
    }
    Some(Config {
        volume: (state.value(ID, "volume").as_f64().unwrap_or(0.5) as f32).clamp(0.0, 1.0),
        quality: state
            .value(ID, "quality")
            .as_str()
            .unwrap_or("Normal")
            .to_owned(),
        trigger_unfocused: state
            .value(ID, "triggerWhenUnfocused")
            .as_bool()
            .unwrap_or(true),
        ignore_bots: state.value(ID, "ignoreBots").as_bool().unwrap_or(true),
        ignore_blocked: state.value(ID, "ignoreBlocked").as_bool().unwrap_or(true),
    })
}

fn boom(quality: &str, volume: f32) {
    let (url, cache_key) = sound_source(quality);
    crate::sounds::play_external_cached(cache_key, url, volume);
}

impl Root {
    pub(in crate::ui) fn moyai_on_message(
        &self,
        channel_id: Id,
        data: &Value,
        window_active: bool,
    ) {
        if crate::plugins::bypassed() || self.channel != Some(channel_id) {
            return;
        }
        let Some(cfg) = crate::plugins::with(read_in) else {
            return;
        };
        if !cfg.trigger_unfocused && !window_active {
            return;
        }
        if cfg.ignore_bots && data["author"]["bot"].as_bool().unwrap_or(false) {
            return;
        }
        let author = data["author"]["id"]
            .as_str()
            .and_then(|s| s.parse::<Id>().ok());
        if cfg.ignore_blocked && author.is_some_and(|u| self.is_blocked(u)) {
            return;
        }
        let Some(content) = data["content"].as_str() else {
            return;
        };
        let count = count_moyais(content);
        if count == 0 {
            return;
        }
        let quality = cfg.quality.clone();
        let volume = cfg.volume;
        let _ = std::thread::Builder::new()
            .name("cloudcord-moyai".into())
            .spawn(move || {
                for i in 0..count {
                    boom(&quality, volume);
                    if i + 1 < count {
                        std::thread::sleep(std::time::Duration::from_millis(300));
                    }
                }
            });
    }

    pub(in crate::ui) fn moyai_on_reaction(
        &self,
        channel_id: Id,
        user_id: Id,
        emoji_name: &str,
        window_active: bool,
    ) {
        if crate::plugins::bypassed() || self.channel != Some(channel_id) {
            return;
        }
        let Some(cfg) = crate::plugins::with(read_in) else {
            return;
        };
        if !cfg.trigger_unfocused && !window_active {
            return;
        }
        if cfg.ignore_bots && self.stores.users.get(&user_id).is_some_and(|u| u.bot) {
            return;
        }
        if cfg.ignore_blocked && self.is_blocked(user_id) {
            return;
        }
        if is_moyai_emoji_name(emoji_name) {
            boom(&cfg.quality, cfg.volume);
        }
    }

    pub(in crate::ui) fn moyai_on_voice_effect(
        &self,
        emoji_name: Option<&str>,
        window_active: bool,
    ) {
        if crate::plugins::bypassed() {
            return;
        }
        let Some(cfg) = crate::plugins::with(read_in) else {
            return;
        };
        if !cfg.trigger_unfocused && !window_active {
            return;
        }
        if emoji_name.is_some_and(is_moyai_emoji_name) {
            boom(&cfg.quality, cfg.volume);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_by_default_and_reads_all_settings() {
        let mut state = State::default();
        assert!(read_in(&state).is_none());
        state.set_enabled(ID, true);
        let cfg = read_in(&state).unwrap();
        assert_eq!(cfg.quality, "Normal");
        assert!(cfg.trigger_unfocused);
        assert!(cfg.ignore_bots);
        assert!(cfg.ignore_blocked);
    }
}
