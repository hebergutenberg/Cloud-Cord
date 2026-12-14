//! VcNarrator voice cleaning, template formatting, and persisted voice selection
//! (Vencord `src/plugins/vcNarrator`, GPL-3.0-or-later).

use serde_json::Value;
use std::sync::{LazyLock, Mutex};

pub const ID: &str = "VcNarrator";
const STORE_KEY: &str = "plugin-vc-narrator-voice";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VoiceEvent {
    Join,
    Leave,
    Move,
    Mute,
    Unmute,
    Deafen,
    Undeafen,
}

#[derive(Clone, Debug)]
pub struct NarratorConfig {
    pub volume: f32,
    pub rate: f32,
    pub say_own_name: bool,
    pub latin_only: bool,
    pub join_message: String,
    pub leave_message: String,
    pub move_message: String,
    pub mute_message: String,
    pub unmute_message: String,
    pub deafen_message: String,
    pub undeafen_message: String,
}

static SELECTED_VOICE: LazyLock<Mutex<Option<String>>> = LazyLock::new(|| {
    let loaded = crate::storage::get(STORE_KEY)
        .and_then(|v| v.as_str().map(str::to_owned))
        .filter(|s| !s.is_empty());
    Mutex::new(loaded)
});

pub fn selected_voice_id() -> Option<String> {
    SELECTED_VOICE.lock().ok().and_then(|g| g.clone())
}

pub fn set_selected_voice_id(voice_id: Option<String>) {
    let clean = voice_id.filter(|s| !s.trim().is_empty());
    if let Ok(mut guard) = SELECTED_VOICE.lock() {
        *guard = clean.clone();
    }
    match clean {
        Some(id) => crate::storage::set(STORE_KEY, Value::String(id)),
        None => crate::storage::set(STORE_KEY, Value::Null),
    }
}

pub fn clean_name(raw: &str, latin_only: bool) -> String {
    if !latin_only {
        return raw.trim().to_owned();
    }
    let filtered: String = raw
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '_' | '.' | ',' | '\'' | '-'))
        .collect();
    let trimmed = filtered.trim();
    if trimmed.is_empty() {
        raw.trim().to_owned()
    } else {
        trimmed.to_owned()
    }
}

pub fn clamp_volume(val: f64) -> f32 {
    if val.is_finite() {
        (val as f32).clamp(0.0, 1.0)
    } else {
        1.0
    }
}

pub fn clamp_rate(val: f64) -> f32 {
    if val.is_finite() {
        (val as f32).clamp(0.1, 10.0)
    } else {
        1.0
    }
}

pub fn format_message(
    event: VoiceEvent,
    cfg: &NarratorConfig,
    user_display: &str,
    user_nickname: &str,
    is_self: bool,
    channel_name: &str,
) -> String {
    let tpl = match event {
        VoiceEvent::Join => &cfg.join_message,
        VoiceEvent::Leave => &cfg.leave_message,
        VoiceEvent::Move => &cfg.move_message,
        VoiceEvent::Mute => &cfg.mute_message,
        VoiceEvent::Unmute => &cfg.unmute_message,
        VoiceEvent::Deafen => &cfg.deafen_message,
        VoiceEvent::Undeafen => &cfg.undeafen_message,
    };
    let clean_display = clean_name(user_display, cfg.latin_only);
    let clean_nick = clean_name(user_nickname, cfg.latin_only);
    let user_word = if is_self && !cfg.say_own_name {
        "you".to_owned()
    } else if !clean_nick.is_empty() {
        clean_nick.clone()
    } else {
        clean_display.clone()
    };
    let clean_channel = clean_name(channel_name, cfg.latin_only);
    tpl.replace("{{USER}}", &user_word)
        .replace("{{DISPLAY_NAME}}", &clean_display)
        .replace(
            "{{NICKNAME}}",
            if clean_nick.is_empty() {
                &clean_display
            } else {
                &clean_nick
            },
        )
        .replace("{{CHANNEL}}", &clean_channel)
        .trim()
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_self_and_others_correctly() {
        let cfg = NarratorConfig {
            volume: 1.0,
            rate: 1.0,
            say_own_name: false,
            latin_only: true,
            join_message: "{{USER}} joined".into(),
            leave_message: "{{USER}} left".into(),
            move_message: "{{USER}} moved to {{CHANNEL}}".into(),
            mute_message: "{{USER}} muted".into(),
            unmute_message: "{{USER}} unmuted".into(),
            deafen_message: "{{USER}} deafened".into(),
            undeafen_message: "{{USER}} undeafen".into(),
        };
        assert_eq!(
            format_message(
                VoiceEvent::Mute,
                &cfg,
                "Alice 🎵",
                "Alice 🎵",
                true,
                "General"
            ),
            "you muted"
        );
        assert_eq!(
            format_message(
                VoiceEvent::Move,
                &cfg,
                "Bob ✨",
                "Bobby",
                false,
                "Lounge 🔊"
            ),
            "Bobby moved to Lounge"
        );
    }
}
