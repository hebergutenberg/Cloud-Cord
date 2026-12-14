//! RandomVoice (`src/equicordplugins/randomVoice/index.tsx`, GPL-3.0-or-later):
//! button near mute/deafen and keybind to join a random matching voice channel.

use super::super::tooltip::{Side, Tip};
use super::super::{Root, icon};
use crate::plugins::State;
use crate::plugins::random_voice::{
    FilterCriteria, VoiceChannelCandidate, filter_candidates, matches_keystroke,
};
use dc_state::{ChannelKind, Id};
use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, Keystroke, ParentElement,
    StatefulInteractiveElement, Styled, div, px,
};
use serde_json::Value;
use std::cell::Cell;
use std::collections::HashSet;

const ID: &str = "RandomVoice";

#[derive(Clone, Debug)]
struct Config {
    keybind: String,
    keybind_enabled: bool,
    auto_navigate: bool,
    auto_camera: bool,
    auto_stream: bool,
    self_mute: bool,
    self_deafen: bool,
    leave_empty: bool,
    criteria: FilterCriteria,
}

thread_local! {
    static ROLL_SEED: Cell<u64> = const { Cell::new(0) };
}

fn read_in(state: &State) -> Option<Config> {
    if !state.is_on(ID) {
        return None;
    }
    let keybind = state
        .value(ID, "keybind")
        .as_str()
        .unwrap_or("Ctrl+Shift+R")
        .to_owned();
    let keybind_enabled = state.value(ID, "keybindEnabled").as_bool().unwrap_or(false);
    let criteria = FilterCriteria {
        user_amount_op: state
            .value(ID, "UserAmountOperation")
            .as_str()
            .unwrap_or("<")
            .to_owned(),
        user_amount: state.value(ID, "UserAmount").as_f64().unwrap_or(3.0) as usize,
        spaces_left_op: state
            .value(ID, "spacesLeftOperation")
            .as_str()
            .unwrap_or("<")
            .to_owned(),
        spaces_left: state.value(ID, "spacesLeft").as_f64().unwrap_or(3.0) as usize,
        vc_limit_op: state
            .value(ID, "vcLimitOperation")
            .as_str()
            .unwrap_or("<")
            .to_owned(),
        vc_limit: state.value(ID, "vcLimit").as_f64().unwrap_or(5.0) as usize,
        servers_raw: state.value(ID, "Servers").as_str().unwrap_or("").to_owned(),
        avoid_stages: state.value(ID, "avoidStages").as_bool().unwrap_or(false),
        avoid_afk: state.value(ID, "avoidAfk").as_bool().unwrap_or(false),
        prioritize_friends: state
            .value(ID, "prioritizeFriends")
            .as_bool()
            .unwrap_or(false),
        mute: state.value(ID, "mute").as_bool().unwrap_or(false),
        deafen: state.value(ID, "deafen").as_bool().unwrap_or(false),
        video: state.value(ID, "video").as_bool().unwrap_or(false),
        stream: state.value(ID, "stream").as_bool().unwrap_or(false),
        include_states: state.value(ID, "includeStates").as_bool().unwrap_or(false),
        avoid_states: state.value(ID, "avoidStates").as_bool().unwrap_or(false),
        current_channel_id: None,
    };
    Some(Config {
        keybind,
        keybind_enabled,
        auto_navigate: state.value(ID, "autoNavigate").as_bool().unwrap_or(false),
        auto_camera: state.value(ID, "autoCamera").as_bool().unwrap_or(false),
        auto_stream: state.value(ID, "autoStream").as_bool().unwrap_or(false),
        self_mute: state.value(ID, "selfMute").as_bool().unwrap_or(false),
        self_deafen: state.value(ID, "selfDeafen").as_bool().unwrap_or(false),
        leave_empty: state.value(ID, "leaveEmpty").as_bool().unwrap_or(false),
        criteria,
    })
}

pub(in crate::ui) fn on() -> bool {
    !crate::plugins::bypassed() && crate::plugins::with(read_in).is_some()
}

impl Root {
    fn voice_candidates(&self) -> Vec<VoiceChannelCandidate> {
        let friend_ids: HashSet<Id> = self
            .stores
            .relationships
            .iter()
            .filter_map(|(&uid, &kind)| (kind == 1).then_some(uid))
            .collect();
        let mut out = Vec::new();
        for guild in &self.stores.guilds {
            let afk_id = self.stores.afk_channels.get(&guild.id).copied();
            let voice_states = self.stores.voice_states.get(&guild.id);
            for ch in &guild.channels {
                let is_voice = matches!(ch.kind, ChannelKind::Voice | ChannelKind::Other(13));
                if !is_voice {
                    continue;
                }
                if !self.can_in_channel(ch, dc_state::permissions::CONNECT) {
                    continue;
                }
                let states: Vec<&dc_state::VoiceState> = voice_states
                    .into_iter()
                    .flatten()
                    .filter(|s| s.channel_id == ch.id)
                    .collect();
                out.push(VoiceChannelCandidate {
                    guild_id: guild.id,
                    channel_id: ch.id,
                    is_stage: ch.kind == ChannelKind::Other(13),
                    is_afk: afk_id == Some(ch.id),
                    user_limit: (ch.user_limit > 0)
                        .then(|| u32::try_from(ch.user_limit).unwrap_or(u32::MAX)),
                    user_count: states.len(),
                    has_friend: states.iter().any(|s| friend_ids.contains(&s.user_id)),
                    any_muted: states.iter().any(|s| s.self_mute || s.mute),
                    any_deafened: states.iter().any(|s| s.self_deaf || s.deaf),
                    any_video: states.iter().any(|s| s.self_video),
                    any_stream: states.iter().any(|s| s.self_stream),
                });
            }
        }
        out
    }

    pub(in crate::ui) fn join_random_voice_channel(&mut self, cx: &mut Context<Self>) {
        if crate::plugins::bypassed() {
            return;
        }
        let Some(mut cfg) = crate::plugins::with(read_in) else {
            return;
        };
        cfg.criteria.current_channel_id = self.call.as_ref().map(|c| c.channel);
        let candidates = self.voice_candidates();
        let filtered = filter_candidates(&candidates, &cfg.criteria);
        if filtered.is_empty() {
            self.put_app_toast(
                "No voice channels matched RandomVoice criteria.".to_owned(),
                false,
                cx,
            );
            return;
        }
        let roll = ROLL_SEED.with(|cell| {
            let now = chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0) as u64;
            let next = cell
                .get()
                .wrapping_mul(6364136223846793005)
                .wrapping_add(now ^ 1442695040888963407);
            cell.set(next);
            next
        });
        let picked = filtered[(roll as usize) % filtered.len()];
        let (guild_id, channel_id) = (picked.guild_id, picked.channel_id);
        if cfg.self_mute && !self.self_mute {
            self.toggle_self_mute(cx);
        }
        if cfg.self_deafen && !self.self_deaf {
            self.toggle_self_deaf(cx);
        }
        self.request_join_voice(guild_id, channel_id, cx);
        if cfg.auto_navigate {
            self.select(guild_id, Some(channel_id));
        }
        if cfg.auto_camera
            && !self
                .call
                .as_ref()
                .is_some_and(|c| c.controls.camera_wanted())
        {
            self.voice_camera_toggle(cx);
        }
        if cfg.auto_stream {
            self.put_app_toast(
                "Joined random voice channel (stream preference set).".to_owned(),
                true,
                cx,
            );
        }
        cx.notify();
    }

    pub(in crate::ui) fn random_voice_button(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !on() {
            return None;
        }
        let btn = div()
            .id("random-voice-panel-btn")
            .size(px(32.))
            .rounded(px(8.))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .hover(|s| s.bg(super::super::color("--background-mod-normal")))
            .child(icon("theme_editor_dice", 18., "--interactive-icon-default"))
            .on_click(cx.listener(|this, _, _, cx| {
                this.tip = None;
                this.join_random_voice_channel(cx);
            }));
        Some(
            self.with_tip(
                "random-voice-btn",
                Tip::text("Join Random Voice Channel", Side::Top),
                btn,
                cx,
            )
            .into_any_element(),
        )
    }

    pub(in crate::ui) fn random_voice_key_down(
        &mut self,
        ks: &Keystroke,
        is_held: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        if is_held || crate::plugins::bypassed() {
            return false;
        }
        let Some(cfg) = crate::plugins::with(read_in) else {
            return false;
        };
        if !cfg.keybind_enabled {
            return false;
        }
        if matches_keystroke(
            &cfg.keybind,
            &ks.key,
            ks.modifiers.control,
            ks.modifiers.shift,
            ks.modifiers.alt,
            ks.modifiers.platform,
        ) {
            self.join_random_voice_channel(cx);
            return true;
        }
        false
    }

    pub(in crate::ui) fn random_voice_on_voice_state(
        &mut self,
        data: &Value,
        cx: &mut Context<Self>,
    ) {
        if crate::plugins::bypassed() {
            return;
        }
        let Some(cfg) = crate::plugins::with(read_in) else {
            return;
        };
        if !cfg.leave_empty {
            return;
        }
        let Some(call) = self.call.as_ref() else {
            return;
        };
        let Some(me) = self.stores.current_user.as_ref().map(|u| u.id) else {
            return;
        };
        let event_user = data["user_id"].as_str().and_then(|s| s.parse::<Id>().ok());
        if event_user == Some(me) {
            return;
        }
        let other_count = self
            .stores
            .voice_states
            .values()
            .flatten()
            .filter(|s| s.channel_id == call.channel && s.user_id != me)
            .count();
        if other_count == 0 {
            self.join_random_voice_channel(cx);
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
        assert_eq!(cfg.keybind, "Ctrl+Shift+R");
        assert!(!cfg.keybind_enabled);
        assert_eq!(cfg.criteria.user_amount, 3);
        assert!(!cfg.self_mute);
    }
}
