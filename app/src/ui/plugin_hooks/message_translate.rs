//! MessageTranslate (`src/equicordplugins/messageTranslate`, GPL-3.0-or-later):
//! automatically translates incoming messages to your target language with caching and ignore filters.

use super::super::Root;
use super::super::color;
use crate::net::Request;
use crate::plugins::translate_ext::{
    ShowOriginalMode, TranslateService, normalize_lang, parse_csv_set,
};
use crate::plugins::{self, State};
use dc_state::{Id, Message};
use gpui::{AnyElement, Context, IntoElement, ParentElement, Styled, div, px};
use serde_json::Value;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

const ID: &str = "MessageTranslate";
const KEY_PREFIX: &str = "plugin-msgtrans:";

#[derive(Clone, Debug)]
struct Cfg {
    target: String,
    excluded: HashSet<String>,
    confidence: f64,
    auto_translate: bool,
    skip_own: bool,
    skip_bots: bool,
    ignored_guilds: HashSet<String>,
    ignored_channels: HashSet<String>,
    ignored_users: HashSet<String>,
    show_indicator: bool,
    show_original: ShowOriginalMode,
}

#[derive(Clone)]
struct CachedTrans {
    original: String,
    translated: String,
    src_lang: String,
}

#[derive(Default)]
struct Cache {
    entries: HashMap<Id, CachedTrans>,
    failed: HashMap<Id, String>,
    in_flight: HashMap<Id, String>,
}

thread_local! {
    static CACHE: RefCell<Cache> = RefCell::new(Cache::default());
}

fn read_in(state: &State) -> Option<Cfg> {
    if !state.is_on(ID) {
        return None;
    }
    let flag = |k: &str| state.value(ID, k) == Value::Bool(true);
    let target = state
        .value(ID, "targetLanguage")
        .as_str()
        .unwrap_or("en")
        .to_owned();
    let excl_val = state.value(ID, "excludedLanguages");
    let excl = excl_val.as_str().unwrap_or("en");
    let conf = state
        .value(ID, "confidenceRequirement")
        .as_f64()
        .unwrap_or(0.8)
        .clamp(0.0, 1.0);
    let guilds_val = state.value(ID, "ignoredGuilds");
    let guilds = guilds_val.as_str().unwrap_or("");
    let chans_val = state.value(ID, "ignoredChannels");
    let chans = chans_val.as_str().unwrap_or("");
    let users_val = state.value(ID, "ignoredUsers");
    let users = users_val.as_str().unwrap_or("");
    let show_orig_val = state.value(ID, "showOriginal");
    let show_orig_raw = show_orig_val.as_str().unwrap_or("no-orig");
    Some(Cfg {
        target,
        excluded: parse_csv_set(excl),
        confidence: conf,
        auto_translate: flag("autoTranslate"),
        skip_own: flag("skipOwnMessages"),
        skip_bots: flag("skipBotMessages"),
        ignored_guilds: parse_csv_set(guilds),
        ignored_channels: parse_csv_set(chans),
        ignored_users: parse_csv_set(users),
        show_indicator: flag("showIndicator"),
        show_original: ShowOriginalMode::parse(show_orig_raw),
    })
}

impl Root {
    fn message_translate_eligible(&self, cfg: &Cfg, msg: &Message) -> bool {
        if !cfg.auto_translate || msg.content.trim().is_empty() {
            return false;
        }
        if cfg.skip_own
            && self
                .stores
                .current_user
                .as_ref()
                .is_some_and(|u| u.id == msg.author.id)
        {
            return false;
        }
        if cfg.skip_bots && msg.author.bot {
            return false;
        }
        if cfg.ignored_users.contains(&msg.author.id.to_string()) {
            return false;
        }
        if cfg.ignored_channels.contains(&msg.channel_id.to_string()) {
            return false;
        }
        if let Some(guild) = self.guild
            && cfg.ignored_guilds.contains(&guild.to_string())
        {
            return false;
        }
        true
    }

    pub(in crate::ui) fn message_translate_fetched(
        &mut self,
        key: &str,
        body: &Value,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(id_str) = key.strip_prefix(KEY_PREFIX) else {
            return false;
        };
        let Ok(id) = id_str.parse::<Id>() else {
            return true;
        };
        let cfg = plugins::with(read_in);
        let original = CACHE.with(|c| c.borrow_mut().in_flight.remove(&id));
        if let (Some(cfg), Some(orig), Some(true), Some(text)) =
            (cfg, original, body["ok"].as_bool(), body["text"].as_str())
        {
            let src = body["src"].as_str().unwrap_or("en").to_owned();
            let conf = body["confidence"].as_f64().unwrap_or(1.0);
            let norm_src = normalize_lang(&src);
            if !cfg.excluded.contains(&norm_src)
                && conf >= cfg.confidence
                && text.trim() != orig.trim()
            {
                CACHE.with(|c| {
                    c.borrow_mut().entries.insert(
                        id,
                        CachedTrans {
                            original: orig,
                            translated: text.to_owned(),
                            src_lang: src,
                        },
                    );
                });
            } else {
                CACHE.with(|c| {
                    c.borrow_mut().failed.insert(id, orig);
                });
            }
            cx.notify();
        }
        true
    }

    pub(in crate::ui) fn message_translate_override(&self, msg: &Message) -> Option<String> {
        if plugins::bypassed() {
            return None;
        }
        let cfg = plugins::with(read_in)?;
        if !self.message_translate_eligible(&cfg, msg) {
            return None;
        }
        let cached = CACHE.with(|c| c.borrow().entries.get(&msg.id).cloned());
        if let Some(hit) = cached {
            if hit.original == msg.content {
                if cfg.show_original == ShowOriginalMode::TransInSubtext {
                    return None;
                }
                return Some(hit.translated);
            }
            CACHE.with(|c| {
                c.borrow_mut().entries.remove(&msg.id);
            });
        }
        let skip = CACHE.with(|c| {
            let st = c.borrow();
            st.in_flight.contains_key(&msg.id)
                || st.failed.get(&msg.id).is_some_and(|f| f == &msg.content)
        });
        if !skip {
            let id = msg.id;
            let content = msg.content.clone();
            let target = cfg.target.clone();
            CACHE.with(|c| {
                c.borrow_mut().in_flight.insert(id, content.clone());
            });
            let _ = self.requests.send(Request::PluginTranslateExt {
                key: format!("{KEY_PREFIX}{id}"),
                service: TranslateService::Google,
                secret: String::new(),
                source: "auto".to_owned(),
                target,
                text: content,
            });
        }
        None
    }

    pub(in crate::ui) fn message_translate_accessory(&self, msg: &Message) -> Option<AnyElement> {
        if plugins::bypassed() {
            return None;
        }
        let cfg = plugins::with(read_in)?;
        if !self.message_translate_eligible(&cfg, msg) {
            return None;
        }
        let hit = CACHE.with(|c| c.borrow().entries.get(&msg.id).cloned())?;
        if hit.original != msg.content {
            return None;
        }
        match cfg.show_original {
            ShowOriginalMode::NoOrig => {
                if !cfg.show_indicator {
                    return None;
                }
                Some(
                    div()
                        .mt(px(2.))
                        .text_size(px(11.))
                        .text_color(color("--text-muted"))
                        .child(format!("(translated from {})", hit.src_lang))
                        .into_any_element(),
                )
            }
            ShowOriginalMode::OrigInSubtext => Some(
                div()
                    .mt(px(2.))
                    .text_size(px(11.))
                    .text_color(color("--text-muted"))
                    .child(format!("Original ({}): {}", hit.src_lang, hit.original))
                    .into_any_element(),
            ),
            ShowOriginalMode::TransInSubtext => Some(
                div()
                    .mt(px(2.))
                    .text_size(px(12.))
                    .text_color(color("--text-muted"))
                    .child(format!(
                        "Translation ({}): {}",
                        hit.src_lang, hit.translated
                    ))
                    .into_any_element(),
            ),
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
        let cfg = read_in(&state).expect("enabled");
        assert_eq!(cfg.target, "en");
        assert!(cfg.excluded.contains("en"));
        assert!((cfg.confidence - 0.8).abs() < 1e-6);
        assert!(cfg.auto_translate);
        assert!(cfg.skip_own);
        assert!(!cfg.skip_bots);
        assert!(cfg.ignored_guilds.is_empty());
        assert!(cfg.ignored_channels.is_empty());
        assert!(cfg.ignored_users.is_empty());
        assert!(cfg.show_indicator);
        assert_eq!(cfg.show_original, ShowOriginalMode::NoOrig);
    }
}
