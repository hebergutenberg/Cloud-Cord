//! Text to speech for Speak Message, where the official client uses the browser's `speechSynthesis`: a thread
//! owning the system voice (WinRT on Windows through the `tts` crate), told what to say or to stop.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::time::Duration;

/// Calls made while the voice is silent (capture builds), oldest first.
static SPOKEN: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

/// Capture builds and runs with `CLOUDCORD_SILENT_SPEECH` never reach the system voice.
fn silent() -> bool {
    cfg!(feature = "capture") || std::env::var_os("CLOUDCORD_SILENT_SPEECH").is_some()
}

/// The recorded calls, for the harness.
#[cfg(feature = "capture")]
pub fn spoken_log() -> Vec<String> {
    SPOKEN.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VoiceInfo {
    pub id: String,
    pub name: String,
}

static VOICES: std::sync::Mutex<Vec<VoiceInfo>> = std::sync::Mutex::new(Vec::new());

pub fn cached_voices() -> Vec<VoiceInfo> {
    VOICES
        .lock()
        .map(|v| v.clone())
        .unwrap_or_default()
}

fn store_voices(voice: &tts::Tts) {
    if let Ok(list) = voice.voices() {
        let mapped: Vec<VoiceInfo> = list
            .into_iter()
            .map(|v| VoiceInfo {
                id: v.id(),
                name: v.name(),
            })
            .collect();
        if let Ok(mut guard) = VOICES.lock() {
            *guard = mapped;
        }
    }
}

enum Command {
    Speak(String, f32),
    SpeakWith {
        text: String,
        rate: f32,
        volume: Option<f32>,
        voice_id: Option<String>,
    },
    RefreshVoices,
    Stop,
}

pub struct Speech {
    commands: std::sync::Mutex<Option<Sender<Command>>>,
    speaking: Arc<AtomicBool>,
}

impl Speech {
    pub fn new() -> Self {
        Self {
            commands: std::sync::Mutex::new(None),
            speaking: Arc::new(AtomicBool::new(false)),
        }
    }

    fn ensure_worker(&self) -> Option<Sender<Command>> {
        let mut slot = self.commands.lock().ok()?;
        if let Some(sender) = slot.as_ref() {
            return Some(sender.clone());
        }
        let (commands, received) = mpsc::channel::<Command>();
        let flag = self.speaking.clone();
        std::thread::Builder::new()
            .name("speech".into())
            .spawn(move || {
                let mut voice = match tts::Tts::default() {
                    Ok(voice) => voice,
                    Err(error) => {
                        tracing::warn!("text to speech unavailable: {error}");
                        flag.store(false, Ordering::SeqCst);
                        return;
                    }
                };
                store_voices(&voice);
                loop {
                    let next = if flag.load(Ordering::SeqCst) {
                        received.recv_timeout(Duration::from_millis(200))
                    } else {
                        received.recv().map_err(|_| RecvTimeoutError::Disconnected)
                    };
                    match next {
                        Ok(Command::Speak(text, rate)) => {
                            // `TTSStore.speechRate`: 1 is the voice's normal pace; the engine's own range bounds it.
                            let rate = if rate > 0. { rate } else { 1. };
                            let _ = voice.set_rate(
                                (voice.normal_rate() * rate)
                                    .clamp(voice.min_rate(), voice.max_rate()),
                            );
                            let _ = voice.set_volume(voice.normal_volume());
                            // `interrupt`: a new message replaces the one being read.
                            if voice.speak(text, true).is_ok() {
                                flag.store(true, Ordering::SeqCst);
                            } else {
                                flag.store(false, Ordering::SeqCst);
                            }
                        }
                        Ok(Command::SpeakWith {
                            text,
                            rate,
                            volume,
                            voice_id,
                        }) => {
                            let rate = if rate > 0. { rate } else { 1. };
                            let _ = voice.set_rate(
                                (voice.normal_rate() * rate)
                                    .clamp(voice.min_rate(), voice.max_rate()),
                            );
                            if let Some(vol) = volume {
                                let v = voice.min_volume()
                                    + (voice.max_volume() - voice.min_volume())
                                        * vol.clamp(0.0, 1.0);
                                let _ = voice.set_volume(v);
                            } else {
                                let _ = voice.set_volume(voice.normal_volume());
                            }
                            if let Some(wanted_id) = voice_id
                                && let Ok(list) = voice.voices()
                                && let Some(found) = list.iter().find(|v| v.id() == wanted_id)
                            {
                                let _ = voice.set_voice(found);
                            }
                            if voice.speak(text, true).is_ok() {
                                flag.store(true, Ordering::SeqCst);
                            } else {
                                flag.store(false, Ordering::SeqCst);
                            }
                        }
                        Ok(Command::RefreshVoices) => {
                            store_voices(&voice);
                        }
                        Ok(Command::Stop) => {
                            let _ = voice.stop();
                            flag.store(false, Ordering::SeqCst);
                        }
                        Err(RecvTimeoutError::Timeout) => {
                            if flag.load(Ordering::SeqCst) && !voice.is_speaking().unwrap_or(false)
                            {
                                flag.store(false, Ordering::SeqCst);
                            }
                        }
                        Err(RecvTimeoutError::Disconnected) => return,
                    }
                }
            })
            .ok()?;
        *slot = Some(commands.clone());
        Some(commands)
    }

    pub fn refresh_voices(&self) {
        if silent() {
            return;
        }
        if let Some(commands) = self.ensure_worker() {
            let _ = commands.send(Command::RefreshVoices);
        }
    }

    pub fn speak_with(
        &self,
        text: String,
        rate: f32,
        volume: Option<f32>,
        voice_id: Option<String>,
    ) {
        self.speaking.store(true, Ordering::SeqCst);
        if silent() {
            let vol = volume.unwrap_or(1.0);
            SPOKEN
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(format!("speak rate={rate:.2} vol={vol:.2} text={text:?}"));
            return;
        }
        let Some(commands) = self.ensure_worker() else {
            self.speaking.store(false, Ordering::SeqCst);
            return;
        };
        if commands
            .send(Command::SpeakWith {
                text,
                rate,
                volume,
                voice_id,
            })
            .is_err()
        {
            self.speaking.store(false, Ordering::SeqCst);
        }
    }

    pub fn speak(&self, text: String, rate: f32) {
        self.speaking.store(true, Ordering::SeqCst);
        if silent() {
            // The capture harness never makes a sound: the call is written down and `speech log` reads it back.
            SPOKEN
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(format!("speak rate={rate:.2} text={text:?}"));
            return;
        }
        if let Some(commands) = self.ensure_worker() {
            let _ = commands.send(Command::Speak(text, rate));
        } else {
            self.speaking.store(false, Ordering::SeqCst);
        }
    }

    pub fn stop(&self) {
        if silent() {
            self.speaking.store(false, Ordering::SeqCst);
            SPOKEN
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push("stop".to_owned());
            return;
        }
        if let Some(commands) = self.commands.lock().ok().and_then(|slot| slot.clone()) {
            let _ = commands.send(Command::Stop);
        } else {
            self.speaking.store(false, Ordering::SeqCst);
        }
    }

    pub fn is_speaking(&self) -> bool {
        self.speaking.load(Ordering::SeqCst)
    }
}

/// `v_` in module 596339: spoilers read as "Spoiler", custom emoji as "Emoji name", then
/// `{username} said {body}`, or `{username} replied to {replyUsername} {body}` for a reply.
pub fn utterance(
    username: &str,
    content: &str,
    reply_to: Option<&str>,
    resolve_user: impl Fn(&str) -> Option<String>,
) -> String {
    let mut body = String::new();
    let mut rest = content;
    // `||spoiler||` becomes the word.
    while let Some(start) = rest.find("||") {
        let Some(end) = rest[start + 2..].find("||") else {
            break;
        };
        body.push_str(&rest[..start]);
        body.push_str("Spoiler");
        rest = &rest[start + 2 + end + 2..];
    }
    body.push_str(rest);
    // `<@id>` / `<@!id>` become names, `<a:name:id>` / `<:name:id>` "Emoji name".
    let mut out = String::new();
    let mut text = body.as_str();
    while let Some(start) = text.find('<') {
        out.push_str(&text[..start]);
        let tail = &text[start..];
        let Some(end) = tail.find('>') else {
            out.push_str(tail);
            text = "";
            break;
        };
        let inner = &tail[1..end];
        if let Some(id) = inner
            .strip_prefix("@!")
            .or_else(|| inner.strip_prefix('@'))
            .filter(|id| id.chars().all(|c| c.is_ascii_digit()))
        {
            out.push_str(&resolve_user(id).unwrap_or_else(|| "unknown-user".to_owned()));
        } else if let Some(emoji) = inner.strip_prefix("a:").or_else(|| inner.strip_prefix(':')) {
            let name = emoji.split(':').next().unwrap_or_default();
            out.push_str(&format!("Emoji {name}"));
        } else {
            out.push_str(&tail[..=end]);
        }
        text = &tail[end + 1..];
    }
    out.push_str(text);
    match reply_to {
        Some(reply) => format!("{username} replied to {reply} {out}"),
        None => format!("{username} said {out}"),
    }
}

#[cfg(test)]
mod tests {
    use super::utterance;

    #[test]
    fn reads_like_the_official_client() {
        let resolve = |id: &str| (id == "5").then(|| "lorean".to_owned());
        assert_eq!(
            utterance("onugeccen", "hi ||secret|| <@5> <:pog:12>", None, resolve),
            "onugeccen said hi Spoiler lorean Emoji pog"
        );
        assert_eq!(
            utterance("a", "yes", Some("b"), |_| None),
            "a replied to b yes"
        );
    }
}
