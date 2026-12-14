//! ShowSongName (`src/equicordplugins/showSongName`, GPL-3.0-or-later):
//! renders the track title (`details`) instead of artist (`state`) on compact Spotify activity lines.

use crate::plugins::State;
use serde_json::Value;

const ID: &str = "ShowSongName";

pub(super) fn song_name_in(state: &State, activity: &Value) -> Option<String> {
    if !state.is_on(ID) {
        return None;
    }
    if activity["type"].as_u64() == Some(2) && activity["name"].as_str() == Some("Spotify") {
        return activity["details"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
    }
    None
}

pub(in crate::ui) fn override_activity_text(activity: &Value) -> Option<String> {
    if crate::plugins::bypassed() {
        return None;
    }
    crate::plugins::with(|state| song_name_in(state, activity))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn returns_spotify_song_title_when_enabled() {
        let activity =
            json!({"type": 2, "name": "Spotify", "details": "Song Title", "state": "Artist"});
        assert_eq!(song_name_in(&State::default(), &activity), None);
        let mut state = State::default();
        state.set_enabled(ID, true);
        assert_eq!(
            song_name_in(&state, &activity).as_deref(),
            Some("Song Title")
        );
    }
}
