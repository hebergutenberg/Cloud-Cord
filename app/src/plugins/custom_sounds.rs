//! CustomSounds (`src/equicordplugins/customSounds/index.tsx`, GPL-3.0-or-later):
//! catalog of Discord UI sounds and per-sound override resolution (pack mapping, custom local file, and volume).

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug)]
pub(crate) struct SoundEntry {
    pub id: &'static str,
    pub name: &'static str,
    pub seasonal: &'static [&'static str],
}

pub(crate) const SOUND_CATALOG: &[SoundEntry] = &[
    SoundEntry {
        id: "activity_end",
        name: "Activity End",
        seasonal: &[],
    },
    SoundEntry {
        id: "activity_launch",
        name: "Activity Launch",
        seasonal: &[],
    },
    SoundEntry {
        id: "activity_user_join",
        name: "Activity User Join",
        seasonal: &[],
    },
    SoundEntry {
        id: "activity_user_left",
        name: "Activity User Left",
        seasonal: &[],
    },
    SoundEntry {
        id: "asmr_message1",
        name: "ASMR Message",
        seasonal: &[],
    },
    SoundEntry {
        id: "bit_message1",
        name: "Bit Message",
        seasonal: &[],
    },
    SoundEntry {
        id: "bop_message1",
        name: "Bop Message",
        seasonal: &[],
    },
    SoundEntry {
        id: "call_calling",
        name: "Call Calling",
        seasonal: &["halloween_call_calling", "winter_call_calling"],
    },
    SoundEntry {
        id: "call_ringing",
        name: "Call Ringing",
        seasonal: &[
            "halloween_call_ringing",
            "winter_call_ringing",
            "call_ringing_beat",
            "call_ringing_snow_halation",
            "call_ringing_snowsgiving",
        ],
    },
    SoundEntry {
        id: "clip_error",
        name: "Clip Error",
        seasonal: &[],
    },
    SoundEntry {
        id: "clip_save",
        name: "Clip Save",
        seasonal: &[],
    },
    SoundEntry {
        id: "ddr-down",
        name: "DDR Down",
        seasonal: &[],
    },
    SoundEntry {
        id: "ddr-left",
        name: "DDR Left",
        seasonal: &[],
    },
    SoundEntry {
        id: "ddr-right",
        name: "DDR Right",
        seasonal: &[],
    },
    SoundEntry {
        id: "ddr-up",
        name: "DDR Up",
        seasonal: &[],
    },
    SoundEntry {
        id: "deafen",
        name: "Deafen",
        seasonal: &["halloween_deafen", "winter_deafen"],
    },
    SoundEntry {
        id: "discodo",
        name: "Discodo",
        seasonal: &[],
    },
    SoundEntry {
        id: "disconnect",
        name: "Disconnect",
        seasonal: &["halloween_disconnect", "winter_disconnect"],
    },
    SoundEntry {
        id: "ducky_message1",
        name: "Ducky Message",
        seasonal: &[],
    },
    SoundEntry {
        id: "hang_status_select",
        name: "Hang Status Select",
        seasonal: &[],
    },
    SoundEntry {
        id: "highfive_clap",
        name: "Highfive Clap",
        seasonal: &[],
    },
    SoundEntry {
        id: "highfive_whistle",
        name: "Highfive Whistle",
        seasonal: &[],
    },
    SoundEntry {
        id: "human_man",
        name: "Human Man",
        seasonal: &[],
    },
    SoundEntry {
        id: "lofi_message1",
        name: "LoFi Message",
        seasonal: &[],
    },
    SoundEntry {
        id: "mention1",
        name: "Mention 1 (@role)",
        seasonal: &[],
    },
    SoundEntry {
        id: "mention2",
        name: "Mention 2 (@everyone)",
        seasonal: &[],
    },
    SoundEntry {
        id: "mention3",
        name: "Mention 3 (@here)",
        seasonal: &[],
    },
    SoundEntry {
        id: "message1",
        name: "Message 1 (Generic)",
        seasonal: &["halloween_message1"],
    },
    SoundEntry {
        id: "message2",
        name: "Message 2 (Reply in Server)",
        seasonal: &[],
    },
    SoundEntry {
        id: "message3",
        name: "Message 3 (DMs and Group DMs)",
        seasonal: &[],
    },
    SoundEntry {
        id: "mute",
        name: "Mute",
        seasonal: &["halloween_mute", "winter_mute"],
    },
    SoundEntry {
        id: "overlayunlock",
        name: "Overlay Unlock",
        seasonal: &[],
    },
    SoundEntry {
        id: "poggermode_achievement_unlock",
        name: "Poggermode Achievement",
        seasonal: &[],
    },
    SoundEntry {
        id: "poggermode_applause",
        name: "Poggermode Applause",
        seasonal: &[],
    },
    SoundEntry {
        id: "poggermode_enabled",
        name: "Poggermode Enabled",
        seasonal: &[],
    },
    SoundEntry {
        id: "poggermode_message_send",
        name: "Poggermode Message",
        seasonal: &[],
    },
    SoundEntry {
        id: "ptt_start",
        name: "PTT Start",
        seasonal: &[],
    },
    SoundEntry {
        id: "ptt_stop",
        name: "PTT Stop",
        seasonal: &[],
    },
    SoundEntry {
        id: "reconnect",
        name: "Reconnect",
        seasonal: &[],
    },
    SoundEntry {
        id: "robot_man",
        name: "Robot Man",
        seasonal: &[],
    },
    SoundEntry {
        id: "stage_waiting",
        name: "Stage Waiting",
        seasonal: &[],
    },
    SoundEntry {
        id: "stream_ended",
        name: "Stream Ended",
        seasonal: &[],
    },
    SoundEntry {
        id: "stream_started",
        name: "Stream Started",
        seasonal: &[],
    },
    SoundEntry {
        id: "stream_user_joined",
        name: "Stream User Joined",
        seasonal: &[],
    },
    SoundEntry {
        id: "stream_user_left",
        name: "Stream User Left",
        seasonal: &[],
    },
    SoundEntry {
        id: "success",
        name: "Success",
        seasonal: &[],
    },
    SoundEntry {
        id: "undeafen",
        name: "Undeafen",
        seasonal: &["halloween_undeafen", "winter_undeafen"],
    },
    SoundEntry {
        id: "unmute",
        name: "Unmute",
        seasonal: &["halloween_unmute", "winter_unmute"],
    },
    SoundEntry {
        id: "user_join",
        name: "User Join",
        seasonal: &["halloween_user_join", "winter_user_join"],
    },
    SoundEntry {
        id: "user_leave",
        name: "User Leave",
        seasonal: &["halloween_user_leave", "winter_user_leave"],
    },
    SoundEntry {
        id: "user_moved",
        name: "User Moved",
        seasonal: &[],
    },
    SoundEntry {
        id: "vibing_wumpus",
        name: "Vibing Wumpus",
        seasonal: &[],
    },
];

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct SoundOverride {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_selected")]
    pub selected_sound: String,
    #[serde(default = "default_volume")]
    pub volume: f32,
    #[serde(default)]
    pub file_path: String,
}

fn default_selected() -> String {
    "default".to_owned()
}

fn default_volume() -> f32 {
    100.0
}

impl Default for SoundOverride {
    fn default() -> Self {
        Self {
            enabled: false,
            selected_sound: default_selected(),
            volume: default_volume(),
            file_path: String::new(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct CustomSoundsData {
    #[serde(default)]
    pub overrides: BTreeMap<String, SoundOverride>,
}

/// Resolves a possibly seasonal asset name to its canonical sound id (`halloween_mute` -> `mute`).
pub(crate) fn canonical_sound_id(name: &str) -> &str {
    for entry in SOUND_CATALOG {
        if entry.id == name || entry.seasonal.contains(&name) {
            return entry.id;
        }
    }
    name
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ResolvedOverride {
    pub mapped_sound: Option<String>,
    pub file_path: Option<String>,
    pub volume_factor: f32,
}

pub(crate) fn resolve_override(
    pack_id: &str,
    raw_sound: &str,
    data: &CustomSoundsData,
) -> Option<ResolvedOverride> {
    let canonical = canonical_sound_id(raw_sound);
    let mut mapped_sound = if !pack_id.is_empty() {
        Some(pack_map(pack_id, canonical).to_owned())
    } else {
        None
    };
    let ov = data.overrides.get(canonical);
    let mut file_path = None;
    let mut volume_factor = 1.0f32;
    if let Some(ov) = ov.filter(|o| o.enabled) {
        volume_factor = (ov.volume / 100.0).clamp(0.0, 2.0);
        if ov.selected_sound == "custom" && !ov.file_path.trim().is_empty() {
            file_path = Some(ov.file_path.clone());
        } else if ov.selected_sound != "default" && ov.selected_sound != "custom" {
            mapped_sound = Some(ov.selected_sound.clone());
        }
    }
    if mapped_sound.is_none() && file_path.is_none() && (volume_factor - 1.0).abs() < f32::EPSILON {
        return None;
    }
    Some(ResolvedOverride {
        mapped_sound,
        file_path,
        volume_factor,
    })
}

fn pack_map<'a>(pack_id: &str, canonical: &'a str) -> &'a str {
    match (pack_id, canonical) {
        ("retro", "message1") => "bit_message1",
        ("bop", "message1") => "bop_message1",
        ("ducky", "message1") => "ducky_message1",
        ("lofi", "message1") => "lofi_message1",
        ("asmr", "message1") => "asmr_message1",
        ("discodo", "message1") => "discodo",
        ("halloween", "call_calling") => "halloween_call_calling",
        ("halloween", "call_ringing") => "halloween_call_ringing",
        ("halloween", "message1") => "halloween_message1",
        ("halloween", "deafen") => "halloween_deafen",
        ("halloween", "undeafen") => "halloween_undeafen",
        ("halloween", "mute") => "halloween_mute",
        ("halloween", "unmute") => "halloween_unmute",
        ("halloween", "disconnect") => "halloween_disconnect",
        ("halloween", "user_join") => "halloween_user_join",
        ("halloween", "user_leave") => "halloween_user_leave",
        ("winter_holiday", "call_calling") => "winter_call_calling",
        ("winter_holiday", "call_ringing") => "winter_call_ringing",
        ("winter_holiday", "deafen") => "winter_deafen",
        ("winter_holiday", "undeafen") => "winter_undeafen",
        ("winter_holiday", "mute") => "winter_mute",
        ("winter_holiday", "unmute") => "winter_unmute",
        ("winter_holiday", "disconnect") => "winter_disconnect",
        ("winter_holiday", "user_join") => "winter_user_join",
        ("winter_holiday", "user_leave") => "winter_user_leave",
        _ => canonical,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_seasonal_sound_ids_and_custom_file_overrides() {
        assert_eq!(canonical_sound_id("halloween_mute"), "mute");
        let mut data = CustomSoundsData::default();
        data.overrides.insert(
            "mute".into(),
            SoundOverride {
                enabled: true,
                selected_sound: "custom".into(),
                volume: 60.0,
                file_path: "C:\\sounds\\pop.wav".into(),
            },
        );
        let res = resolve_override("retro", "halloween_mute", &data).unwrap();
        assert_eq!(res.file_path.as_deref(), Some("C:\\sounds\\pop.wav"));
        assert!((res.volume_factor - 0.6).abs() < 1e-4);
    }
}
