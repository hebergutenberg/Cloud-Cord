//! VoiceChannelLog (`src/equicordplugins/voiceChannelLog`, GPL-3.0-or-later):
//! captures voice state transitions & soundboard effects into persistent per-channel history,
//! adds header/channel-menu entrypoints, and renders the Voice Channel Logs modal.

use super::super::tooltip::{Side, Tip};
use super::super::{Root, color, icon};
use crate::net::Request;
use crate::plugins::State;
use crate::plugins::voice_channel_log::{
    EventKind, LogEntry, LogFilters, VoiceStateSnapshot, append_capped, diff_voice_state,
};
use dc_state::Id;
use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, MouseButton, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, deferred, div, prelude::*, px, rgba,
};
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::HashMap;

const ID: &str = "VoiceChannelLog";
const STORAGE_KEY: &str = "plugin-voice-channel-log";

#[derive(Default)]
struct LogState {
    loaded: bool,
    by_channel: HashMap<u64, Vec<LogEntry>>,
    snapshots: HashMap<u64, VoiceStateSnapshot>,
    modal_channel: Option<Id>,
}

thread_local! {
    static STATE: RefCell<LogState> = RefCell::new(LogState::default());
}

fn read_in(state: &State) -> Option<(LogFilters, String, f32)> {
    if !state.is_on(ID) {
        return None;
    }
    let filters = LogFilters {
        join_leave: state.value(ID, "logJoinLeave") != Value::Bool(false),
        soundboard: state.value(ID, "logSoundboard") != Value::Bool(false),
        mute_deafen: state.value(ID, "logMuteDeafen") != Value::Bool(false),
        video: state.value(ID, "logVideo") != Value::Bool(false),
        stream: state.value(ID, "logStream") != Value::Bool(false),
        activity: state.value(ID, "logActivity") != Value::Bool(false),
        ignore_blocked: state.value(ID, "ignoreBlockedUsers") == Value::Bool(true),
    };
    let file_type = state
        .value(ID, "soundboardFileType")
        .as_str()
        .unwrap_or(".ogg")
        .to_owned();
    let volume = state
        .value(ID, "soundboardVolume")
        .as_f64()
        .unwrap_or(0.5)
        .clamp(0.0, 1.0) as f32;
    Some((filters, file_type, volume))
}

pub(in crate::ui) fn on() -> bool {
    !crate::plugins::bypassed() && crate::plugins::with(|s| read_in(s).is_some())
}

pub(in crate::ui) fn filters_and_audio() -> Option<(LogFilters, String, f32)> {
    if crate::plugins::bypassed() {
        return None;
    }
    crate::plugins::with(read_in)
}

fn ensure_loaded(st: &mut LogState) {
    if st.loaded {
        return;
    }
    st.loaded = true;
    if let Some(val) = crate::storage::get(STORAGE_KEY)
        && let Ok(parsed) = serde_json::from_value::<HashMap<u64, Vec<LogEntry>>>(val)
    {
        st.by_channel = parsed;
    }
}

fn save_history(by_channel: &HashMap<u64, Vec<LogEntry>>) {
    crate::storage::set(STORAGE_KEY, json!(by_channel));
}

pub(in crate::ui) fn close_modal() -> bool {
    STATE.with(|c| c.borrow_mut().modal_channel.take().is_some())
}

fn snapshot_from_json(guild: Option<Id>, data: &Value) -> Option<VoiceStateSnapshot> {
    let user_id = data["user_id"].as_str()?.parse::<u64>().ok()?;
    let channel_id = data["channel_id"]
        .as_str()
        .and_then(|s| s.parse::<u64>().ok());
    Some(VoiceStateSnapshot {
        user_id,
        channel_id,
        guild_id: guild.filter(|&g| g != 0),
        self_mute: data["self_mute"].as_bool().unwrap_or(false),
        self_deaf: data["self_deaf"].as_bool().unwrap_or(false),
        server_mute: data["mute"].as_bool().unwrap_or(false),
        server_deaf: data["deaf"].as_bool().unwrap_or(false),
        self_video: data["self_video"].as_bool().unwrap_or(false),
        self_stream: data["self_stream"].as_bool().unwrap_or(false),
        requested_to_speak: data["request_to_speak_timestamp"].as_str().is_some(),
    })
}

fn format_time(ts_ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ts_ms)
        .map(|dt| {
            dt.with_timezone(&chrono::Local)
                .format("%H:%M:%S")
                .to_string()
        })
        .unwrap_or_else(|| "--:--:--".to_owned())
}

fn describe_entry(root: &Root, entry: &LogEntry) -> String {
    match entry.kind {
        EventKind::Join => "Joined the voice channel".to_owned(),
        EventKind::Leave => "Left the voice channel".to_owned(),
        EventKind::Move => {
            let other = entry
                .other_channel_id
                .and_then(|id| root.channel_name_of(id))
                .unwrap_or_else(|| {
                    entry
                        .other_channel_id
                        .map_or_else(|| "another channel".to_owned(), |id| format!("#{id}"))
                });
            format!("Moved ({other})")
        }
        EventKind::Mute(on) => if on {
            "Muted microphone"
        } else {
            "Unmuted microphone"
        }
        .to_owned(),
        EventKind::Deafen(on) => if on { "Deafened" } else { "Undeafened" }.to_owned(),
        EventKind::ServerMute(on) => if on { "Server muted" } else { "Server unmuted" }.to_owned(),
        EventKind::ServerDeafen(on) => if on {
            "Server deafened"
        } else {
            "Server undeafened"
        }
        .to_owned(),
        EventKind::Video(on) => if on {
            "Turned camera on"
        } else {
            "Turned camera off"
        }
        .to_owned(),
        EventKind::Stream(on) => if on {
            "Started screenshare"
        } else {
            "Stopped screenshare"
        }
        .to_owned(),
        EventKind::RequestToSpeak(on) => if on {
            "Requested to speak"
        } else {
            "Cleared speak request"
        }
        .to_owned(),
        EventKind::Soundboard => {
            let name = entry
                .sound_id
                .as_deref()
                .and_then(|sid| {
                    root.soundboard
                        .defaults
                        .iter()
                        .chain(root.soundboard.guilds.values().flatten())
                        .find(|s| s.id == sid)
                        .map(|s| s.name.as_str())
                })
                .unwrap_or("soundboard sound");
            format!("Played {name}")
        }
    }
}

impl Root {
    fn channel_name_of(&self, channel_id: Id) -> Option<String> {
        self.stores.guilds.iter().find_map(|g| {
            g.channels
                .iter()
                .find(|c| c.id == channel_id)
                .map(|c| c.name.clone())
        })
    }

    pub(in crate::ui) fn open_voice_channel_log(&mut self, channel_id: Id, cx: &mut Context<Self>) {
        STATE.with(|c| {
            let mut st = c.borrow_mut();
            ensure_loaded(&mut st);
            st.modal_channel = Some(channel_id);
        });
        cx.notify();
    }

    pub(in crate::ui) fn voice_channel_log_snapshot_from_store(
        &self,
        user: Id,
    ) -> Option<VoiceStateSnapshot> {
        let (&guild_id, state) =
            self.stores.voice_states.iter().find_map(|(gid, list)| {
                list.iter().find(|s| s.user_id == user).map(|s| (gid, s))
            })?;
        Some(VoiceStateSnapshot {
            user_id: state.user_id,
            channel_id: Some(state.channel_id),
            guild_id: (guild_id != 0).then_some(guild_id),
            self_mute: state.self_mute,
            self_deaf: state.self_deaf,
            server_mute: state.mute,
            server_deaf: state.deaf,
            self_video: state.self_video,
            self_stream: state.self_stream,
            requested_to_speak: state.request_to_speak_timestamp.is_some(),
        })
    }

    pub(in crate::ui) fn voice_channel_log_on_voice_state(
        &self,
        guild: Option<Id>,
        data: &Value,
        prev_snapshot: Option<VoiceStateSnapshot>,
    ) {
        let Some((filters, _, _)) = filters_and_audio() else {
            return;
        };
        let Some(after) = snapshot_from_json(guild, data) else {
            return;
        };
        if filters.ignore_blocked && self.is_blocked(after.user_id) {
            return;
        }
        let user_name = self
            .stores
            .users
            .get(&after.user_id)
            .map(|u| u.display_name().to_owned())
            .unwrap_or_else(|| after.user_id.to_string());
        let now_ms = chrono::Utc::now().timestamp_millis();
        STATE.with(|cell| {
            let mut st = cell.borrow_mut();
            ensure_loaded(&mut st);
            let before = st.snapshots.get(&after.user_id).cloned().or(prev_snapshot);
            let entries = diff_voice_state(now_ms, &user_name, before.as_ref(), &after);
            if after.channel_id.is_some() {
                st.snapshots.insert(after.user_id, after.clone());
            } else {
                st.snapshots.remove(&after.user_id);
            }
            let mut changed = false;
            for entry in entries {
                if filters.allows(entry.kind, false) {
                    let list = st.by_channel.entry(entry.channel_id).or_default();
                    append_capped(list, entry);
                    changed = true;
                }
            }
            if changed {
                save_history(&st.by_channel);
            }
        });
    }

    pub(in crate::ui) fn voice_channel_log_on_effect(&self, data: &Value) {
        let Some((filters, _, _)) = filters_and_audio() else {
            return;
        };
        let Some(channel_id) = data["channel_id"]
            .as_str()
            .and_then(|s| s.parse::<u64>().ok())
        else {
            return;
        };
        let Some(user_id) = data["user_id"].as_str().and_then(|s| s.parse::<u64>().ok()) else {
            return;
        };
        let Some(sound_id) = data["sound_id"]
            .as_str()
            .map(str::to_owned)
            .or_else(|| data["sound_id"].as_u64().map(|n| n.to_string()))
        else {
            return;
        };
        let blocked = self.is_blocked(user_id);
        if !filters.allows(EventKind::Soundboard, blocked) {
            return;
        }
        let user_name = self
            .stores
            .users
            .get(&user_id)
            .map(|u| u.display_name().to_owned())
            .unwrap_or_else(|| user_id.to_string());
        let entry = LogEntry {
            timestamp_ms: chrono::Utc::now().timestamp_millis(),
            channel_id,
            guild_id: data["guild_id"]
                .as_str()
                .and_then(|s| s.parse::<u64>().ok()),
            user_id,
            user_name,
            kind: EventKind::Soundboard,
            other_channel_id: None,
            sound_id: Some(sound_id),
            sound_emoji: data["emoji"]["name"].as_str().map(str::to_owned),
        };
        STATE.with(|cell| {
            let mut st = cell.borrow_mut();
            ensure_loaded(&mut st);
            let list = st.by_channel.entry(channel_id).or_default();
            append_capped(list, entry);
            save_history(&st.by_channel);
        });
    }

    pub(in crate::ui) fn voice_channel_log_toolbar_button(
        &self,
        _channel: Option<Id>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !on() {
            return None;
        }
        let voice_open = self
            .current_channel()
            .filter(|c| {
                matches!(
                    c.kind,
                    dc_state::ChannelKind::Voice | dc_state::ChannelKind::Other(13)
                )
            })
            .map(|c| c.id);
        let target_ch = voice_open.or_else(|| self.call.as_ref().map(|c| c.channel))?;
        Some(
            self.header_stop(
                self.with_tip(
                    "voice-channel-log",
                    Tip::text("View Voice Channel Logs", Side::Bottom),
                    div()
                        .id("voice-channel-log-btn")
                        .size(px(32.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .child(icon("voice_channel", 20., "--text-muted")),
                    cx,
                ),
                "voice-channel-log",
                cx,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.tip = None;
                this.open_voice_channel_log(target_ch, cx);
            }))
            .into_any_element(),
        )
    }

    pub(in crate::ui) fn voice_channel_log_dialog(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let channel_id = STATE.with(|c| c.borrow().modal_channel)?;
        let entries: Vec<LogEntry> = STATE.with(|c| {
            let mut st = c.borrow_mut();
            ensure_loaded(&mut st);
            st.by_channel.get(&channel_id).cloned().unwrap_or_default()
        });
        let audio_cfg = filters_and_audio();
        let file_ext = audio_cfg
            .as_ref()
            .map(|(_, ext, _)| ext.clone())
            .unwrap_or_else(|| ".ogg".to_owned());
        let volume = audio_cfg.as_ref().map_or(0.5, |(_, _, v)| *v);
        let ch_name = self
            .channel_name_of(channel_id)
            .unwrap_or_else(|| format!("#{channel_id}"));

        Some(
            deferred(
                div()
                    .id("vcl-modal-backdrop")
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .bg(rgba(0x0000_0099))
                    .flex()
                    .items_center()
                    .justify_center()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|_this, _, _, cx| {
                            close_modal();
                            cx.notify();
                        }),
                    )
                    .child(
                        div()
                            .id("vcl-modal-card")
                            .w(px(540.))
                            .max_h(px(580.))
                            .rounded(px(12.))
                            .bg(color("--modal-background"))
                            .border_1()
                            .border_color(color("--border-subtle"))
                            .flex()
                            .flex_col()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .child(
                                div()
                                    .p(px(16.))
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .border_b_1()
                                    .border_color(color("--border-subtle"))
                                    .child(
                                        div()
                                            .text_size(px(16.))
                                            .font_weight(FontWeight(700.))
                                            .text_color(color("--text-strong"))
                                            .child(format!("Voice Channel Log — {ch_name}")),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(8.))
                                            .children((!entries.is_empty()).then(|| {
                                                super::action_chip(
                                                    "vcl-clear",
                                                    "Clear Logs",
                                                    false,
                                                    false,
                                                )
                                                .on_click(cx.listener(move |_this, _, _, cx| {
                                                    STATE.with(|c| {
                                                        let mut st = c.borrow_mut();
                                                        st.by_channel.remove(&channel_id);
                                                        save_history(&st.by_channel);
                                                    });
                                                    cx.notify();
                                                }))
                                            }))
                                            .child(
                                                div()
                                                    .id("vcl-close")
                                                    .size(px(28.))
                                                    .rounded(px(6.))
                                                    .cursor_pointer()
                                                    .hover(|s| {
                                                        s.bg(color("--background-mod-subtle"))
                                                    })
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .on_click(cx.listener(|_this, _, _, cx| {
                                                        close_modal();
                                                        cx.notify();
                                                    }))
                                                    .child(icon(
                                                        "modal_close",
                                                        16.,
                                                        "--interactive-icon-default",
                                                    )),
                                            ),
                                    ),
                            )
                            .child(
                                div()
                                    .id("vcl-scroll")
                                    .overflow_y_scroll()
                                    .p(px(12.))
                                    .flex()
                                    .flex_col()
                                    .gap(px(6.))
                                    .when(entries.is_empty(), |this| {
                                        this.child(
                                            div()
                                                .py(px(24.))
                                                .text_center()
                                                .text_size(px(13.))
                                                .text_color(color("--text-muted"))
                                                .child("No voice events logged for this channel yet."),
                                        )
                                    })
                                    .children(entries.into_iter().enumerate().map(|(idx, entry)| {
                                        let desc = describe_entry(self, &entry);
                                        let time = format_time(entry.timestamp_ms);
                                        let sound_id = entry.sound_id.clone();
                                        let ext = file_ext.clone();
                                        div()
                                            .id(SharedString::from(format!("vcl-row-{idx}")))
                                            .px(px(10.))
                                            .py(px(8.))
                                            .rounded(px(8.))
                                            .bg(color("--background-base-lower"))
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .gap(px(8.))
                                            .child(
                                                div()
                                                    .min_w(px(0.))
                                                    .flex_1()
                                                    .flex()
                                                    .flex_col()
                                                    .child(
                                                        div()
                                                            .text_size(px(13.))
                                                            .font_weight(FontWeight(600.))
                                                            .text_color(color("--text-default"))
                                                            .truncate()
                                                            .child(format!(
                                                                "[{}] {}",
                                                                time, entry.user_name
                                                            )),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_size(px(12.))
                                                            .text_color(color("--text-muted"))
                                                            .truncate()
                                                            .child(desc),
                                                    ),
                                            )
                                            .when_some(sound_id, |row, sid| {
                                                let play_sid = sid.clone();
                                                let dl_sid = sid.clone();
                                                row.child(
                                                    div()
                                                        .flex()
                                                        .items_center()
                                                        .gap(px(4.))
                                                        .child(
                                                            super::action_chip(
                                                                SharedString::from(format!(
                                                                    "vcl-play-{idx}"
                                                                )),
                                                                "Play",
                                                                true,
                                                                false,
                                                            )
                                                            .on_click(cx.listener(
                                                                move |this, _, _, cx| {
                                                                    this.soundboard_play(
                                                                        &play_sid,
                                                                        f64::from(volume),
                                                                        None,
                                                                        1.,
                                                                    );
                                                                    cx.notify();
                                                                },
                                                            )),
                                                        )
                                                        .child(
                                                            super::action_chip(
                                                                SharedString::from(format!(
                                                                    "vcl-dl-{idx}"
                                                                )),
                                                                "Save",
                                                                false,
                                                                false,
                                                            )
                                                            .on_click(cx.listener(
                                                                move |this, _, _, cx| {
                                                                    let ext_clean =
                                                                        ext.trim_start_matches('.');
                                                                    let _ = this.requests.send(
                                                                        Request::DownloadAll {
                                                                            files: vec![(
                                                                                vec![format!(
                                                                                    "https://cdn.discordapp.com/soundboard-sounds/{dl_sid}"
                                                                                )],
                                                                                format!(
                                                                                    "{dl_sid}.{ext_clean}"
                                                                                ),
                                                                            )],
                                                                            archive: format!(
                                                                                "{dl_sid}.zip"
                                                                            ),
                                                                            key: String::new(),
                                                                        },
                                                                    );
                                                                    this.put_app_toast(
                                                                        format!(
                                                                            "Downloading sound {dl_sid}.{ext_clean}..."
                                                                        ),
                                                                        true,
                                                                        cx,
                                                                    );
                                                                },
                                                            )),
                                                        ),
                                                )
                                            })
                                    })),
                            ),
                    ),
            )
            .with_priority(18)
            .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_state_and_all_filters_follow_voice_channel_log() {
        let mut state = State::default();
        assert_eq!(read_in(&state), None);
        state.set_enabled(ID, true);
        let (f, ext, vol) = read_in(&state).unwrap();
        assert!(f.join_leave && f.soundboard && f.mute_deafen && f.video && f.stream && f.activity);
        assert!(!f.ignore_blocked);
        assert_eq!(ext, ".ogg");
        assert!((vol - 0.5).abs() < 1e-4);

        state.set_value(ID, "logJoinLeave", &json!(false));
        state.set_value(ID, "logSoundboard", &json!(false));
        state.set_value(ID, "logMuteDeafen", &json!(false));
        state.set_value(ID, "logVideo", &json!(false));
        state.set_value(ID, "logStream", &json!(false));
        state.set_value(ID, "logActivity", &json!(false));
        state.set_value(ID, "ignoreBlockedUsers", &json!(true));
        state.set_value(ID, "soundboardFileType", &json!(".mp3"));
        state.set_value(ID, "soundboardVolume", &json!(0.85));
        let (f2, ext2, vol2) = read_in(&state).unwrap();
        assert!(
            !f2.join_leave
                && !f2.soundboard
                && !f2.mute_deafen
                && !f2.video
                && !f2.stream
                && !f2.activity
        );
        assert!(f2.ignore_blocked);
        assert_eq!(ext2, ".mp3");
        assert!((vol2 - 0.85).abs() < 1e-4);
    }
}
