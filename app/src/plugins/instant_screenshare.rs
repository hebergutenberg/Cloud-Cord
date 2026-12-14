//! InstantScreenshare (Equicord `src/equicordplugins/instantScreenshare`, GPL-3.0-or-later):
//! pure source persistence, voice join eligibility, and mute/deafen selection.

use dc_media::camera::CameraDevice;
use dc_media::screen::{Source, SourceId};

const STORE_KEY: &str = "plugin-instant-screenshare";

#[derive(Clone, Debug)]
pub(crate) enum MediaChoice {
    Screen(Source),
    Camera(CameraDevice),
}

/// Serializes `SourceId` cleanly for persistent storage in `storage.json`.
pub(crate) fn screen_key(id: SourceId) -> String {
    match id {
        SourceId::Display(raw) => format!("screen:{raw}:0"),
        SourceId::Window(raw) => format!("window:{raw}:0"),
    }
}

pub(crate) fn camera_key(id: &str) -> String {
    format!("camera:{id}")
}

pub(crate) fn load_saved_media() -> String {
    crate::storage::get(STORE_KEY)
        .and_then(|v| v["streamMedia"].as_str().map(str::to_owned))
        .unwrap_or_default()
}

pub(crate) fn save_media(key: &str) {
    crate::storage::set(STORE_KEY, serde_json::json!({ "streamMedia": key }));
}

/// Resolves the saved `streamMedia` identifier against current desktop sources and cameras,
/// resetting cleanly to the first available source if not found.
pub(crate) fn resolve_media(
    saved: &str,
    include_video_devices: bool,
    screens: &[Source],
    cameras: &[CameraDevice],
) -> Option<(String, MediaChoice)> {
    if !saved.is_empty() {
        if let Some(found) = screens.iter().find(|s| {
            let key = screen_key(s.id);
            saved == key
                || saved
                    .strip_suffix(":0")
                    .is_some_and(|prefix| key.starts_with(prefix))
        }) {
            return Some((screen_key(found.id), MediaChoice::Screen(found.clone())));
        }
        if include_video_devices
            && let Some(cam) = cameras
                .iter()
                .find(|c| saved == camera_key(&c.id) || saved == c.id)
        {
            return Some((camera_key(&cam.id), MediaChoice::Camera(cam.clone())));
        }
    }
    if let Some(first) = screens.first() {
        return Some((screen_key(first.id), MediaChoice::Screen(first.clone())));
    }
    if include_video_devices && let Some(first) = cameras.first() {
        return Some((camera_key(&first.id), MediaChoice::Camera(first.clone())));
    }
    None
}

/// Equicord gate: never auto-start in a Stage channel (`type === 13`), and in guilds require `STREAM`.
pub(crate) fn channel_allows_stream(is_stage: bool, is_dm: bool, has_stream_perm: bool) -> bool {
    !is_stage && (is_dm || has_stream_perm)
}

/// Returns `(should_toggle_deaf, should_toggle_mute)` matching Equicord's precedence:
/// `if (autoDeafen && !selfDeaf && instant) toggleSelfDeaf() else if (autoMute && !selfMute && instant) toggleSelfMute()`.
pub(crate) fn join_audio_toggles(
    auto_deafen: bool,
    auto_mute: bool,
    self_deaf: bool,
    self_mute: bool,
    instant: bool,
) -> (bool, bool) {
    if !instant {
        return (false, false);
    }
    if auto_deafen && !self_deaf {
        (true, false)
    } else if auto_mute && !self_mute {
        (false, true)
    } else {
        (false, false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn display(id: u64, name: &str) -> Source {
        Source {
            id: SourceId::Display(id),
            name: name.to_owned(),
            width: 1920,
            height: 1080,
            refresh_hz: 60,
            icon: None,
        }
    }

    #[test]
    fn resolves_saved_source_and_falls_back_to_first() {
        let screens = vec![display(1, "Primary"), display(2, "Secondary")];
        let cameras = vec![CameraDevice {
            id: "cam0".into(),
            name: "USB Cam".into(),
        }];

        let (key, choice) = resolve_media("screen:2:0", false, &screens, &cameras).unwrap();
        assert_eq!(key, "screen:2:0");
        assert!(matches!(choice, MediaChoice::Screen(s) if s.name == "Secondary"));

        // Camera only matches while includeVideoDevices is enabled.
        let (_, missing_cam) = resolve_media("camera:cam0", false, &screens, &cameras).unwrap();
        assert!(matches!(missing_cam, MediaChoice::Screen(s) if s.name == "Primary"));

        let (cam_key, cam_choice) = resolve_media("camera:cam0", true, &screens, &cameras).unwrap();
        assert_eq!(cam_key, "camera:cam0");
        assert!(matches!(cam_choice, MediaChoice::Camera(c) if c.name == "USB Cam"));
    }

    #[test]
    fn channel_gate_and_join_audio_precedence_match_original() {
        assert!(channel_allows_stream(false, true, false));
        assert!(channel_allows_stream(false, false, true));
        assert!(!channel_allows_stream(false, false, false));
        assert!(!channel_allows_stream(true, false, true));

        assert_eq!(
            join_audio_toggles(true, true, false, false, true),
            (true, false)
        );
        assert_eq!(
            join_audio_toggles(true, true, true, false, true),
            (false, true)
        );
        assert_eq!(
            join_audio_toggles(false, true, false, false, true),
            (false, true)
        );
        assert_eq!(
            join_audio_toggles(true, true, false, false, false),
            (false, false)
        );
    }
}
