//! VcNarrator UI hooks: voice join/leave/move and self mute/deafen narration + voice picker card
//! (Vencord `src/plugins/vcNarrator`, GPL-3.0-or-later).

use super::super::{Root, color};
use super::action_chip;
use crate::plugins::State;
use crate::plugins::vc_narrator::{
    ID, NarratorConfig, VoiceEvent, clamp_rate, clamp_volume, format_message, selected_voice_id,
    set_selected_voice_id,
};
use dc_state::Id;
use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, px,
};
use serde_json::Value;

fn on() -> bool {
    !crate::plugins::bypassed() && crate::plugins::with(|s| s.is_on(ID))
}

fn bool_of(state: &State, key: &str) -> bool {
    state.value(ID, key) == Value::Bool(true)
}

fn text_of(state: &State, key: &str) -> String {
    state.value(ID, key).as_str().unwrap_or("").to_owned()
}

fn num_of(state: &State, key: &str) -> f64 {
    state.value(ID, key).as_f64().unwrap_or(1.0)
}

fn current_config() -> NarratorConfig {
    crate::plugins::with(|state| NarratorConfig {
        volume: clamp_volume(num_of(state, "volume")),
        rate: clamp_rate(num_of(state, "rate")),
        say_own_name: bool_of(state, "sayOwnName"),
        latin_only: bool_of(state, "latinOnly"),
        join_message: text_of(state, "joinMessage"),
        leave_message: text_of(state, "leaveMessage"),
        move_message: text_of(state, "moveMessage"),
        mute_message: text_of(state, "muteMessage"),
        unmute_message: text_of(state, "unmuteMessage"),
        deafen_message: text_of(state, "deafenMessage"),
        undeafen_message: text_of(state, "undeafenMessage"),
    })
}

impl Root {
    fn speak_narrator_event(&self, event: VoiceEvent, user_id: Id, guild_id: Id, channel_id: Id) {
        if !on() {
            return;
        }
        let me = self.stores.current_user.as_ref().map(|u| u.id);
        let is_self = me == Some(user_id);
        let user = self.stores.users.get(&user_id);
        let display_name = user.map_or("Someone", |u| u.display_name());
        let nickname = self
            .stores
            .members
            .get(guild_id, user_id)
            .and_then(|m| m.nick.as_deref())
            .unwrap_or(display_name);
        let channel_name = self
            .stores
            .guild(guild_id)
            .and_then(|g| g.channels.iter().find(|c| c.id == channel_id))
            .map_or("Voice", |c| c.name.as_str());
        let cfg = current_config();
        let spoken = format_message(event, &cfg, display_name, nickname, is_self, channel_name);
        if !spoken.is_empty() {
            self.speech
                .speak_with(spoken, cfg.rate, Some(cfg.volume), selected_voice_id());
        }
    }

    pub(in crate::ui) fn vc_narrator_on_voice_update(
        &self,
        before_in_call: Option<&[Id]>,
        data: &Value,
    ) {
        if !on() {
            return;
        }
        let Some(call) = &self.call else {
            return;
        };
        let Some(user_id) = data["user_id"].as_str().and_then(|s| s.parse::<Id>().ok()) else {
            return;
        };
        if self
            .stores
            .current_user
            .as_ref()
            .is_some_and(|u| u.id == user_id)
        {
            return;
        }
        let new_ch = data["channel_id"]
            .as_str()
            .and_then(|s| s.parse::<Id>().ok());
        let was_here = before_in_call.is_some_and(|list| list.contains(&user_id));
        let is_here = new_ch == Some(call.channel);

        if !was_here && is_here {
            self.speak_narrator_event(VoiceEvent::Join, user_id, call.guild, call.channel);
        } else if was_here && !is_here {
            if let Some(moved_to) = new_ch {
                self.speak_narrator_event(VoiceEvent::Move, user_id, call.guild, moved_to);
            } else {
                self.speak_narrator_event(VoiceEvent::Leave, user_id, call.guild, call.channel);
            }
        }
    }

    pub(in crate::ui) fn vc_narrator_on_self_mute(&self, muted: bool) {
        let Some(call) = &self.call else {
            return;
        };
        let Some(me) = self.stores.current_user.as_ref().map(|u| u.id) else {
            return;
        };
        let event = if muted {
            VoiceEvent::Mute
        } else {
            VoiceEvent::Unmute
        };
        self.speak_narrator_event(event, me, call.guild, call.channel);
    }

    pub(in crate::ui) fn vc_narrator_on_self_deaf(&self, deafened: bool) {
        let Some(call) = &self.call else {
            return;
        };
        let Some(me) = self.stores.current_user.as_ref().map(|u| u.id) else {
            return;
        };
        let event = if deafened {
            VoiceEvent::Deafen
        } else {
            VoiceEvent::Undeafen
        };
        self.speak_narrator_event(event, me, call.guild, call.channel);
    }

    pub(in crate::ui) fn vc_narrator_settings(&self, cx: &mut Context<Self>) -> AnyElement {
        let voices = crate::speech::cached_voices();
        let selected = selected_voice_id();
        let cfg = current_config();

        let mut voice_list = div()
            .id("vcn-voice-list")
            .max_h(px(160.))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(4.));

        voice_list = voice_list.child(
            div()
                .id("vcn-voice-default")
                .px(px(10.))
                .py(px(6.))
                .rounded(px(6.))
                .cursor_pointer()
                .bg(color(if selected.is_none() {
                    "--background-mod-strong"
                } else {
                    "--background-base-lower"
                }))
                .hover(|s| s.bg(color("--background-mod-subtle")))
                .text_size(px(13.))
                .text_color(color("--text-strong"))
                .child("System Default Voice")
                .on_click(cx.listener(|_, _, _, cx| {
                    set_selected_voice_id(None);
                    cx.notify();
                })),
        );

        for (idx, v) in voices.into_iter().enumerate() {
            let is_sel = selected.as_deref() == Some(v.id.as_str());
            let vid = v.id.clone();
            voice_list = voice_list.child(
                div()
                    .id(SharedString::from(format!("vcn-voice-{idx}")))
                    .px(px(10.))
                    .py(px(6.))
                    .rounded(px(6.))
                    .cursor_pointer()
                    .bg(color(if is_sel {
                        "--background-mod-strong"
                    } else {
                        "--background-base-lower"
                    }))
                    .hover(|s| s.bg(color("--background-mod-subtle")))
                    .text_size(px(13.))
                    .text_color(color("--text-strong"))
                    .child(v.name)
                    .on_click(cx.listener(move |_, _, _, cx| {
                        set_selected_voice_id(Some(vid.clone()));
                        cx.notify();
                    })),
            );
        }

        let speak_preview = |event: VoiceEvent| {
            let text = format_message(event, &cfg, "Sample User", "Sample User", false, "General");
            (text, cfg.rate, cfg.volume)
        };
        let (join_txt, rate, vol) = speak_preview(VoiceEvent::Join);
        let (leave_txt, _, _) = speak_preview(VoiceEvent::Leave);
        let (move_txt, _, _) = speak_preview(VoiceEvent::Move);
        let (mute_txt, _, _) = speak_preview(VoiceEvent::Mute);
        let (deaf_txt, _, _) = speak_preview(VoiceEvent::Deafen);

        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .p(px(12.))
            .rounded(px(8.))
            .bg(color("--background-base-lowest"))
            .border_1()
            .border_color(color("--border-subtle"))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(13.))
                            .font_weight(FontWeight(600.))
                            .text_color(color("--text-strong"))
                            .child("TTS Voice & Preview"),
                    )
                    .child(
                        action_chip("vcn-refresh-voices", "Refresh Voices", false, false).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.speech.refresh_voices();
                                cx.notify();
                            }),
                        ),
                    ),
            )
            .child(voice_list)
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(6.))
                    .child(
                        action_chip("vcn-test-join", "Test Join", false, false).on_click(
                            cx.listener(move |this, _, _, _| {
                                this.speech.speak_with(
                                    join_txt.clone(),
                                    rate,
                                    Some(vol),
                                    selected_voice_id(),
                                );
                            }),
                        ),
                    )
                    .child(
                        action_chip("vcn-test-leave", "Test Leave", false, false).on_click(
                            cx.listener(move |this, _, _, _| {
                                this.speech.speak_with(
                                    leave_txt.clone(),
                                    rate,
                                    Some(vol),
                                    selected_voice_id(),
                                );
                            }),
                        ),
                    )
                    .child(
                        action_chip("vcn-test-move", "Test Move", false, false).on_click(
                            cx.listener(move |this, _, _, _| {
                                this.speech.speak_with(
                                    move_txt.clone(),
                                    rate,
                                    Some(vol),
                                    selected_voice_id(),
                                );
                            }),
                        ),
                    )
                    .child(
                        action_chip("vcn-test-mute", "Test Mute", false, false).on_click(
                            cx.listener(move |this, _, _, _| {
                                this.speech.speak_with(
                                    mute_txt.clone(),
                                    rate,
                                    Some(vol),
                                    selected_voice_id(),
                                );
                            }),
                        ),
                    )
                    .child(
                        action_chip("vcn-test-deaf", "Test Deafen", false, false).on_click(
                            cx.listener(move |this, _, _, _| {
                                this.speech.speak_with(
                                    deaf_txt.clone(),
                                    rate,
                                    Some(vol),
                                    selected_voice_id(),
                                );
                            }),
                        ),
                    ),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_state_disables_vc_narrator() {
        assert!(!on());
    }
}
