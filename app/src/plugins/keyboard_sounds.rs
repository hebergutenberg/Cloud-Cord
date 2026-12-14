//! KeyboardSounds (`src/equicordplugins/keyboardSounds/index.ts`, GPL-3.0-or-later):
//! key category classification and Equibored URL selection for OperaGX and osu! sound packs.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SoundPack {
    OperaGx,
    Osu,
}

impl SoundPack {
    pub(crate) fn from_id(id: &str) -> Self {
        match id {
            "osu" => Self::Osu,
            _ => Self::OperaGx,
        }
    }

    pub(crate) fn id(self) -> &'static str {
        match self {
            Self::OperaGx => "operagx",
            Self::Osu => "osu",
        }
    }
}

pub(crate) const OPERAGX_OTHERS: &[&str] = &[
    "https://github.com/Equicord/Equibored/raw/main/sounds/keyboardSounds/operagx/click1.wav",
    "https://github.com/Equicord/Equibored/raw/main/sounds/keyboardSounds/operagx/click2.wav",
    "https://github.com/Equicord/Equibored/raw/main/sounds/keyboardSounds/operagx/click3.wav",
];
pub(crate) const OPERAGX_BACKSPACES: &[&str] =
    &["https://github.com/Equicord/Equibored/raw/main/sounds/keyboardSounds/operagx/backspace.wav"];

pub(crate) const OSU_OTHERS: &[&str] = &[
    "https://github.com/Equicord/Equibored/raw/main/sounds/keyboardSounds/osu/key-press-1.mp3",
    "https://github.com/Equicord/Equibored/raw/main/sounds/keyboardSounds/osu/key-press-2.mp3",
    "https://github.com/Equicord/Equibored/raw/main/sounds/keyboardSounds/osu/key-press-3.mp3",
    "https://github.com/Equicord/Equibored/raw/main/sounds/keyboardSounds/osu/key-press-4.mp3",
];
pub(crate) const OSU_BACKSPACES: &[&str] =
    &["https://github.com/Equicord/Equibored/raw/main/sounds/keyboardSounds/osu/key-delete.mp3"];
pub(crate) const OSU_CAPS: &[&str] =
    &["https://github.com/Equicord/Equibored/raw/main/sounds/keyboardSounds/osu/key-caps.mp3"];
pub(crate) const OSU_ENTERS: &[&str] =
    &["https://github.com/Equicord/Equibored/raw/main/sounds/keyboardSounds/osu/key-confirm.mp3"];
pub(crate) const OSU_ARROWS: &[&str] =
    &["https://github.com/Equicord/Equibored/raw/main/sounds/keyboardSounds/osu/key-movement.mp3"];

pub(crate) fn pick_sound_url(
    key: &str,
    pack: SoundPack,
    rotation: usize,
) -> Option<(&'static str, String)> {
    let lower = key.to_ascii_lowercase();
    let is_modifier = matches!(
        lower.as_str(),
        "shift" | "control" | "ctrl" | "alt" | "meta" | "super" | "command"
    );
    if is_modifier {
        return None;
    }
    let is_arrow = matches!(
        lower.as_str(),
        "up" | "down" | "left" | "right" | "arrowup" | "arrowdown" | "arrowleft" | "arrowright"
    );
    let is_caps = matches!(lower.as_str(), "capslock" | "caps_lock");

    if pack == SoundPack::OperaGx && (is_arrow || is_caps) {
        return None;
    }

    let (pool, cat) = match (pack, lower.as_str()) {
        (SoundPack::OperaGx, "backspace") => (OPERAGX_BACKSPACES, "back"),
        (SoundPack::OperaGx, _) => (OPERAGX_OTHERS, "other"),
        (SoundPack::Osu, "backspace") => (OSU_BACKSPACES, "back"),
        (SoundPack::Osu, _) if is_caps => (OSU_CAPS, "caps"),
        (SoundPack::Osu, "enter" | "return") => (OSU_ENTERS, "enter"),
        (SoundPack::Osu, _) if is_arrow => (OSU_ARROWS, "arrow"),
        (SoundPack::Osu, _) => (OSU_OTHERS, "other"),
    };
    let idx = rotation % pool.len();
    let url = pool[idx];
    let ext = url.rsplit('.').next().unwrap_or("mp3");
    let cache_key = format!("kb-{}-{}-{idx}.{ext}", pack.id(), cat);
    Some((url, cache_key))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ignores_modifiers_and_routes_osu_categories() {
        assert!(pick_sound_url("shift", SoundPack::OperaGx, 0).is_none());
        assert!(pick_sound_url("up", SoundPack::OperaGx, 0).is_none());
        let (url, key) = pick_sound_url("enter", SoundPack::Osu, 0).unwrap();
        assert!(url.ends_with("key-confirm.mp3"));
        assert_eq!(key, "kb-osu-enter-0.mp3");
    }
}
