//! Animalese (`src/equicordplugins/animalese/index.ts`, GPL-3.0-or-later):
//! synthesizes Animal Crossing style babble on incoming messages in the open channel.

use super::super::Root;
use crate::plugins::State;
use crate::plugins::animalese::{
    all_syllable_names, contains_url, extract_syllables, render_babble, sound_url,
};
use dc_state::Id;
use dc_voice::sound::Decoded;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

const ID: &str = "Animalese";

#[derive(Clone, Debug, PartialEq)]
struct Config {
    volume: f32,
    speed: f32,
    pitch: f32,
    max_len: usize,
    process_own: bool,
    quality: String,
}

fn read_in(state: &State) -> Option<Config> {
    if !state.is_on(ID) {
        return None;
    }
    Some(Config {
        volume: (state.value(ID, "volume").as_f64().unwrap_or(0.5) as f32).clamp(0.0, 1.0),
        speed: (state.value(ID, "speed").as_f64().unwrap_or(1.0) as f32).clamp(0.5, 1.5),
        pitch: (state.value(ID, "pitch").as_f64().unwrap_or(1.0) as f32).clamp(0.75, 1.5),
        max_len: state
            .value(ID, "messageLengthLimit")
            .as_f64()
            .unwrap_or(50.0)
            .clamp(10.0, 500.0) as usize,
        process_own: state
            .value(ID, "processOwnMessages")
            .as_bool()
            .unwrap_or(true),
        quality: state
            .value(ID, "soundQuality")
            .as_str()
            .unwrap_or("high")
            .to_owned(),
    })
}

type ClipCache = std::sync::Mutex<HashMap<String, (u32, Vec<f32>)>>;

fn clip_cache() -> &'static ClipCache {
    static CACHE: OnceLock<ClipCache> = OnceLock::new();
    CACHE.get_or_init(std::sync::Mutex::default)
}

impl Root {
    pub(in crate::ui) fn animalese_on_message(&self, channel_id: Id, data: &Value) {
        if crate::plugins::bypassed() || self.channel != Some(channel_id) {
            return;
        }
        let Some(cfg) = crate::plugins::with(read_in) else {
            return;
        };
        if data["author"]["bot"].as_bool().unwrap_or(false) {
            return;
        }
        let me = self.stores.current_user.as_ref().map(|u| u.id);
        let author = data["author"]["id"]
            .as_str()
            .and_then(|s| s.parse::<Id>().ok());
        if !cfg.process_own && me.is_some() && author == me {
            return;
        }
        let Some(content) = data["content"].as_str() else {
            return;
        };
        if content.trim().is_empty() || contains_url(content) {
            return;
        }
        let syllables = extract_syllables(content, cfg.max_len);
        if syllables.is_empty() {
            return;
        }
        let is_question = content.trim_end().ends_with('?');
        let _ = std::thread::Builder::new()
            .name("cloudcord-animalese".into())
            .spawn(move || {
                let mut clips: HashMap<String, Vec<f32>> = HashMap::new();
                let mut clip_rate = 48_000u32;
                // Fetch missing Equibored syllables lazily into cache on first use.
                for name in all_syllable_names() {
                    let cache_key = format!("animalese-{}-{name}.wav", cfg.quality);
                    if !clip_cache()
                        .lock()
                        .ok()
                        .is_some_and(|m| m.contains_key(&cache_key))
                    {
                        let url = sound_url(&cfg.quality, name);
                        if let Ok(decoded) = crate::sounds::load_external_cached(&cache_key, &url)
                            && let Ok(mut m) = clip_cache().lock()
                        {
                            let ch = usize::from(decoded.channels.max(1));
                            let mono: Vec<f32> = decoded
                                .samples
                                .chunks(ch)
                                .map(|f| f.iter().sum::<f32>() / (ch as f32))
                                .collect();
                            m.insert(cache_key, (decoded.rate, mono));
                        }
                    }
                }
                if let Ok(m) = clip_cache().lock() {
                    for &sym in &syllables {
                        let cache_key = format!("animalese-{}-{sym}.wav", cfg.quality);
                        if let Some((r, samples)) = m.get(&cache_key) {
                            clip_rate = *r;
                            clips.insert(sym.to_owned(), samples.clone());
                        }
                    }
                }
                let samples = render_babble(
                    &syllables,
                    &clips,
                    clip_rate,
                    48_000,
                    cfg.speed,
                    cfg.pitch,
                    is_question,
                );
                if !samples.is_empty() {
                    let decoded = Arc::new(Decoded {
                        rate: 48_000,
                        channels: 1,
                        samples,
                    });
                    crate::sounds::play_decoded(decoded, cfg.volume);
                }
            });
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
        assert_eq!(cfg.max_len, 50);
        assert!(cfg.process_own);
        assert_eq!(cfg.quality, "high");
    }
}
