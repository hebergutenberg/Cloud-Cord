//! VoiceRejoin (`src/equicordplugins/voiceRejoin`, GPL-3.0-or-later):
//! automatically rejoins a voice channel or DM call after restart within the configured timeout.

use super::super::Root;
use crate::plugins::State;
use crate::plugins::voice_rejoin::{ReconnectDecision, SavedVoiceState, evaluate_rejoin};
use dc_state::Id;
use gpui::Context;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::time::Duration;

const ID: &str = "VoiceRejoin";
const STORAGE_KEY: &str = "plugin-voice-rejoin";

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Persisted {
    session: bool,
    saved: Option<SavedVoiceState>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Settings {
    pub delay_secs: u64,
    pub timeout_secs: u64,
    pub prevent_mode: String,
    pub apply_only_to_dms: bool,
}

pub(super) fn read_in(state: &State) -> Option<Settings> {
    if !state.is_on(ID) {
        return None;
    }
    let delay_secs = state
        .value(ID, "rejoinDelay")
        .as_u64()
        .unwrap_or(2)
        .clamp(1, 10);
    let timeout_secs = state
        .value(ID, "rejoinTimeout")
        .as_u64()
        .unwrap_or(30)
        .clamp(5, 120);
    let prevent_mode = state
        .value(ID, "preventReconnectIfCallEnded")
        .as_str()
        .unwrap_or("both")
        .to_owned();
    let apply_only_to_dms = state.value(ID, "applyOnlyToDms") == Value::Bool(true);
    Some(Settings {
        delay_secs,
        timeout_secs,
        prevent_mode,
        apply_only_to_dms,
    })
}

fn load_persisted() -> Persisted {
    if cfg!(test) {
        return Persisted::default();
    }
    crate::storage::get(STORAGE_KEY)
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default()
}

fn save_persisted(data: &Persisted) {
    if cfg!(test) {
        return;
    }
    if let Ok(val) = serde_json::to_value(data) {
        crate::storage::set(STORAGE_KEY, val);
    }
}

impl Root {
    pub(in crate::ui) fn voice_rejoin_on_voice_state(
        &self,
        user_id: Id,
        guild_id: Option<Id>,
        channel_id: Option<Id>,
    ) {
        if crate::plugins::bypassed() || crate::plugins::with(read_in).is_none() {
            return;
        }
        let me = self.stores.current_user.as_ref().map(|u| u.id);
        if Some(user_id) != me {
            return;
        }
        let mut persisted = load_persisted();
        if let Some(ch) = channel_id {
            persisted.session = true;
            persisted.saved = Some(SavedVoiceState {
                guild_id,
                channel_id: ch,
                timestamp_ms: chrono::Utc::now().timestamp_millis(),
            });
        } else {
            persisted.session = false;
        }
        save_persisted(&persisted);
    }

    pub(in crate::ui) fn voice_rejoin_on_leave(&self) {
        if crate::plugins::bypassed() || crate::plugins::with(read_in).is_none() {
            return;
        }
        let mut persisted = load_persisted();
        persisted.session = false;
        save_persisted(&persisted);
    }

    pub(in crate::ui) fn voice_rejoin_on_ready(&mut self, cx: &mut Context<Self>) {
        if crate::plugins::bypassed() {
            return;
        }
        let Some(cfg) = crate::plugins::with(read_in) else {
            return;
        };
        let persisted = load_persisted();
        if !persisted.session || persisted.saved.is_none() {
            if persisted.saved.is_some() {
                save_persisted(&Persisted {
                    session: false,
                    saved: None,
                });
            }
            return;
        }
        let delay = Duration::from_secs(cfg.delay_secs);
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            let _ = this.update(cx, |root, cx| {
                root.voice_rejoin_execute(cx);
            });
        })
        .detach();
    }

    fn voice_rejoin_execute(&mut self, cx: &mut Context<Self>) {
        if crate::plugins::bypassed() {
            return;
        }
        let Some(cfg) = crate::plugins::with(read_in) else {
            return;
        };
        let mut persisted = load_persisted();
        let Some(saved) = persisted.saved.clone() else {
            return;
        };
        let me = self.stores.current_user.as_ref().map(|u| u.id);
        let is_dm = self
            .stores
            .private_channels
            .iter()
            .any(|dm| dm.id == saved.channel_id);
        let guild_exists = !is_dm
            && saved
                .guild_id
                .and_then(|gid| self.stores.guild(gid))
                .is_some_and(|g| g.channels.iter().any(|c| c.id == saved.channel_id));
        if !is_dm && !guild_exists {
            persisted.session = false;
            save_persisted(&persisted);
            return;
        }
        let lookup_guild = if is_dm {
            0
        } else {
            saved.guild_id.unwrap_or(0)
        };
        let others = self
            .stores
            .voice_members(lookup_guild, saved.channel_id)
            .into_iter()
            .filter(|vs| Some(vs.user_id) != me)
            .count();
        let already_in_voice = self.call.is_some()
            || me.is_some_and(|own| {
                self.stores
                    .voice_states
                    .values()
                    .flatten()
                    .any(|vs| vs.user_id == own && vs.channel_id != 0)
            });
        let now_ms = chrono::Utc::now().timestamp_millis();
        match evaluate_rejoin(
            Some(&saved),
            persisted.session,
            now_ms,
            cfg.timeout_secs,
            cfg.apply_only_to_dms,
            &cfg.prevent_mode,
            is_dm,
            others,
            already_in_voice,
        ) {
            ReconnectDecision::Rejoin {
                guild_id,
                channel_id,
            } => {
                self.join_voice(guild_id, channel_id, cx);
                cx.notify();
            }
            ReconnectDecision::ClearSession => {
                persisted.session = false;
                save_persisted(&persisted);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_state_and_settings_follow_voice_rejoin() {
        assert_eq!(read_in(&State::default()), None);
        let mut state = State::default();
        state.set_enabled(ID, true);
        let cfg = read_in(&state).expect("defaults");
        assert_eq!(cfg.delay_secs, 2);
        assert_eq!(cfg.timeout_secs, 30);
        assert_eq!(cfg.prevent_mode, "both");
        assert!(!cfg.apply_only_to_dms);
    }
}
