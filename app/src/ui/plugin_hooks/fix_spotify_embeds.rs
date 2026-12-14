//! FixSpotifyEmbeds UI hook (`Vencord/src/plugins/fixSpotifyEmbeds.desktop`).

use crate::plugins::fix_spotify_embeds::{is_spotify_embed_url, volume_script};

pub(crate) const ID: &str = "FixSpotifyEmbeds";

pub(in crate::ui) fn on() -> bool {
    !crate::plugins::bypassed() && crate::plugins::with(|s| s.is_on(ID))
}

pub(in crate::ui) fn configured_volume() -> Option<f64> {
    if !on() {
        return None;
    }
    let val = crate::plugins::with(|s| s.value(ID, "volume").as_f64()).unwrap_or(10.0);
    Some(val.clamp(0.0, 100.0))
}

pub(in crate::ui) fn script_for_url(url: &str) -> Option<(u32, String)> {
    if !is_spotify_embed_url(url) {
        return None;
    }
    let vol = configured_volume()?;
    let pct = vol.round().clamp(0.0, 100.0) as u32;
    Some((pct, volume_script(vol)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_state_returns_no_script() {
        assert_eq!(configured_volume(), None);
        assert_eq!(
            script_for_url("https://open.spotify.com/embed/track/123"),
            None
        );
    }
}
