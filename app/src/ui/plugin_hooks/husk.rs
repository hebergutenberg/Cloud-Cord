//! Husk (`src/equicordplugins/husk/index.tsx`, GPL-3.0-or-later):
//! hover bar button that reacts to the message with the configured (or active server's) custom emoji.

use super::super::Root;
use crate::net::Request;
use crate::plugins::State;
use crate::plugins::husk::{reaction_path_token, resolve_emoji};
use dc_state::Id;
use gpui::Context;
use serde_json::Value;

const ID: &str = "Husk";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::ui) struct Config {
    pub find_in_server: bool,
    pub emoji_name: String,
    pub emoji_id: String,
}

fn read_in(state: &State) -> Option<Config> {
    if !state.is_on(ID) {
        return None;
    }
    Some(Config {
        find_in_server: state.value(ID, "findInServer") != Value::Bool(false),
        emoji_name: state
            .value(ID, "emojiName")
            .as_str()
            .unwrap_or("husk")
            .to_owned(),
        emoji_id: state
            .value(ID, "emojiID")
            .as_str()
            .unwrap_or("1026532993923293184")
            .to_owned(),
    })
}

pub(in crate::ui) fn on() -> bool {
    !crate::plugins::bypassed() && crate::plugins::with(|s| read_in(s).is_some())
}

fn encode_uri_component(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for byte in raw.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char);
            }
            other => {
                out.push('%');
                out.push(
                    char::from_digit(u32::from(other >> 4), 16)
                        .unwrap()
                        .to_ascii_uppercase(),
                );
                out.push(
                    char::from_digit(u32::from(other & 0xf), 16)
                        .unwrap()
                        .to_ascii_uppercase(),
                );
            }
        }
    }
    out
}

impl Root {
    pub(in crate::ui) fn husk_react(
        &mut self,
        channel_id: Id,
        message_id: Id,
        cx: &mut Context<Self>,
    ) {
        let Some(cfg) = (!crate::plugins::bypassed())
            .then(|| crate::plugins::with(read_in))
            .flatten()
        else {
            return;
        };
        let guild_emojis: Vec<(String, u64)> = self
            .current_guild()
            .map(|guild| {
                guild
                    .emojis
                    .iter()
                    .filter(|e| e.available)
                    .map(|e| (e.name.clone(), e.id))
                    .collect()
            })
            .unwrap_or_default();
        let Some((name, id)) = resolve_emoji(
            cfg.find_in_server,
            &cfg.emoji_name,
            &cfg.emoji_id,
            &guild_emojis,
        ) else {
            self.put_app_toast("No valid Husk emoji configured.".to_owned(), false, cx);
            return;
        };
        let token = reaction_path_token(&name, id);
        let encoded = encode_uri_component(&token);
        let _ = self.requests.send(Request::Rest {
            key: None,
            method: reqwest::Method::PUT,
            route: format!("/channels/{channel_id}/messages/{message_id}/reactions/{encoded}/@me"),
            body: None,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn off_state_and_settings_follow_husk() {
        let mut state = State::default();
        assert_eq!(read_in(&state), None);
        state.set_enabled(ID, true);
        let cfg = read_in(&state).unwrap();
        assert!(cfg.find_in_server);
        assert_eq!(cfg.emoji_name, "husk");
        assert_eq!(cfg.emoji_id, "1026532993923293184");

        state.set_value(ID, "findInServer", &json!(false));
        state.set_value(ID, "emojiName", &json!("skull"));
        state.set_value(ID, "emojiID", &json!("42"));
        let cfg2 = read_in(&state).unwrap();
        assert!(!cfg2.find_in_server);
        assert_eq!(cfg2.emoji_name, "skull");
        assert_eq!(cfg2.emoji_id, "42");
    }
}
