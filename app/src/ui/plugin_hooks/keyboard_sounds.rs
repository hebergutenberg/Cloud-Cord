//! KeyboardSounds (`src/equicordplugins/keyboardSounds/index.ts`, GPL-3.0-or-later):
//! OperaGX and osu! keypress sound effects synced to global keyboard events.

use super::super::Root;
use crate::plugins::State;
use crate::plugins::keyboard_sounds::{SoundPack, pick_sound_url};
use gpui::Keystroke;
use std::cell::Cell;

const ID: &str = "KeyboardSounds";

thread_local! {
    static ROTATION: Cell<usize> = const { Cell::new(0) };
}

fn read_in(state: &State) -> Option<(f32, SoundPack)> {
    if !state.is_on(ID) {
        return None;
    }
    let volume =
        (state.value(ID, "volume").as_f64().unwrap_or(100.0) as f32 / 100.0).clamp(0.0, 1.0);
    let pack = SoundPack::from_id(state.value(ID, "soundPack").as_str().unwrap_or("operagx"));
    Some((volume, pack))
}

impl Root {
    pub(in crate::ui) fn keyboard_sounds_on_key(&self, ks: &Keystroke, is_held: bool) {
        if is_held || crate::plugins::bypassed() {
            return;
        }
        let Some((volume, pack)) = crate::plugins::with(read_in) else {
            return;
        };
        if volume <= 0.0 {
            return;
        }
        let rot = ROTATION.with(|c| {
            let v = c.get();
            c.set(v.wrapping_add(1));
            v
        });
        if let Some((url, cache_key)) = pick_sound_url(&ks.key, pack, rot) {
            crate::sounds::play_external_cached(&cache_key, url, volume);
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
        assert_eq!(read_in(&state), Some((1.0, SoundPack::OperaGx)));
    }
}
