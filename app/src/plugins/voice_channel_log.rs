//! VoiceChannelLog (`src/equicordplugins/voiceChannelLog`, GPL-3.0-or-later):
//! event diffing, soundboard capture, filtering, and bounded channel history storage.

use serde::{Deserialize, Serialize};

pub(crate) const MAX_ENTRIES: usize = 300;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum EventKind {
    Join,
    Leave,
    Move,
    Mute(bool),
    Deafen(bool),
    ServerMute(bool),
    ServerDeafen(bool),
    Video(bool),
    Stream(bool),
    RequestToSpeak(bool),
    Soundboard,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct VoiceStateSnapshot {
    pub user_id: u64,
    pub channel_id: Option<u64>,
    pub guild_id: Option<u64>,
    pub self_mute: bool,
    pub self_deaf: bool,
    pub server_mute: bool,
    pub server_deaf: bool,
    pub self_video: bool,
    pub self_stream: bool,
    pub requested_to_speak: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct LogEntry {
    pub timestamp_ms: i64,
    pub channel_id: u64,
    pub guild_id: Option<u64>,
    pub user_id: u64,
    pub user_name: String,
    pub kind: EventKind,
    #[serde(default)]
    pub other_channel_id: Option<u64>,
    #[serde(default)]
    pub sound_id: Option<String>,
    #[serde(default)]
    pub sound_emoji: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct LogFilters {
    pub join_leave: bool,
    pub soundboard: bool,
    pub mute_deafen: bool,
    pub video: bool,
    pub stream: bool,
    pub activity: bool,
    pub ignore_blocked: bool,
}

impl LogFilters {
    pub(crate) fn allows(self, kind: EventKind, blocked: bool) -> bool {
        if self.ignore_blocked && blocked {
            return false;
        }
        match kind {
            EventKind::Join | EventKind::Leave | EventKind::Move => self.join_leave,
            EventKind::Soundboard => self.soundboard,
            EventKind::Mute(_)
            | EventKind::Deafen(_)
            | EventKind::ServerMute(_)
            | EventKind::ServerDeafen(_) => self.mute_deafen,
            EventKind::Video(_) => self.video,
            EventKind::Stream(_) => self.stream,
            EventKind::RequestToSpeak(_) => self.activity,
        }
    }
}

/// Computes voice channel log entries resulting from transitioning `before` -> `after`.
pub(crate) fn diff_voice_state(
    timestamp_ms: i64,
    user_name: &str,
    before: Option<&VoiceStateSnapshot>,
    after: &VoiceStateSnapshot,
) -> Vec<LogEntry> {
    let mut out = Vec::new();
    let old_ch = before.and_then(|b| b.channel_id);
    let new_ch = after.channel_id;
    let base = |channel_id: u64, kind: EventKind, other: Option<u64>| LogEntry {
        timestamp_ms,
        channel_id,
        guild_id: after.guild_id.or_else(|| before.and_then(|b| b.guild_id)),
        user_id: after.user_id,
        user_name: user_name.to_owned(),
        kind,
        other_channel_id: other,
        sound_id: None,
        sound_emoji: None,
    };
    match (old_ch, new_ch) {
        (None, Some(ch)) => out.push(base(ch, EventKind::Join, None)),
        (Some(ch), None) => out.push(base(ch, EventKind::Leave, None)),
        (Some(from), Some(to)) if from != to => {
            out.push(base(from, EventKind::Move, Some(to)));
            out.push(base(to, EventKind::Move, Some(from)));
        }
        (Some(ch), Some(_)) => {
            if let Some(prev) = before {
                if prev.self_mute != after.self_mute {
                    out.push(base(ch, EventKind::Mute(after.self_mute), None));
                }
                if prev.self_deaf != after.self_deaf {
                    out.push(base(ch, EventKind::Deafen(after.self_deaf), None));
                }
                if prev.server_mute != after.server_mute {
                    out.push(base(ch, EventKind::ServerMute(after.server_mute), None));
                }
                if prev.server_deaf != after.server_deaf {
                    out.push(base(ch, EventKind::ServerDeafen(after.server_deaf), None));
                }
                if prev.self_video != after.self_video {
                    out.push(base(ch, EventKind::Video(after.self_video), None));
                }
                if prev.self_stream != after.self_stream {
                    out.push(base(ch, EventKind::Stream(after.self_stream), None));
                }
                if prev.requested_to_speak != after.requested_to_speak {
                    out.push(base(
                        ch,
                        EventKind::RequestToSpeak(after.requested_to_speak),
                        None,
                    ));
                }
            }
        }
        _ => {}
    }
    out
}

pub(crate) fn append_capped(history: &mut Vec<LogEntry>, entry: LogEntry) {
    history.insert(0, entry);
    if history.len() > MAX_ENTRIES {
        history.truncate(MAX_ENTRIES);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diffs_join_move_leave_and_filters_events() {
        let joined = VoiceStateSnapshot {
            user_id: 1,
            channel_id: Some(10),
            guild_id: Some(99),
            self_mute: false,
            self_deaf: false,
            server_mute: false,
            server_deaf: false,
            self_video: false,
            self_stream: false,
            requested_to_speak: false,
        };
        let entries = diff_voice_state(1000, "Alice", None, &joined);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].kind, EventKind::Join);

        let mut moved = joined.clone();
        moved.channel_id = Some(20);
        let mv = diff_voice_state(2000, "Alice", Some(&joined), &moved);
        assert_eq!(mv.len(), 2);
        assert!(mv.iter().all(|e| e.kind == EventKind::Move));

        let mut streaming = joined.clone();
        streaming.self_stream = true;
        let evs = diff_voice_state(3000, "Alice", Some(&joined), &streaming);
        assert_eq!(evs[0].kind, EventKind::Stream(true));

        let filters = LogFilters {
            stream: true,
            ignore_blocked: true,
            ..LogFilters::default()
        };
        assert!(filters.allows(EventKind::Stream(true), false));
        assert!(!filters.allows(EventKind::Stream(true), true));
        assert!(!filters.allows(EventKind::Join, false));
    }
}
