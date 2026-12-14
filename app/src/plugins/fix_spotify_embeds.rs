//! FixSpotifyEmbeds (`Vencord/src/plugins/fixSpotifyEmbeds.desktop/native.ts`):
//! injects playback volume override into embedded `open.spotify.com/embed/` frames.

/// Clamps `volume_percent` to `[0.0, 100.0]` and returns normalized `0.0..=1.0`.
pub(crate) fn normalized_volume(volume_percent: f64) -> f64 {
    if !volume_percent.is_finite() {
        return 0.1;
    }
    (volume_percent / 100.0).clamp(0.0, 1.0)
}

/// JavaScript snippet injected into Spotify embed pages to apply `volume_percent`.
/// Safe to evaluate repeatedly when the embed loads or when the user adjusts the slider.
pub(crate) fn volume_script(volume_percent: f64) -> String {
    let vol = normalized_volume(volume_percent);
    format!(
        "(function(){{globalThis._vcVolume={vol:.4};if(!globalThis.__gvFixSpotifyVolumePatched){{globalThis.__gvFixSpotifyVolumePatched=true;const orig=Audio.prototype.play;Audio.prototype.play=function(){{try{{this.volume=globalThis._vcVolume;}}catch(_){{}}return orig.apply(this,arguments);}};}}document.querySelectorAll('audio,video').forEach(function(el){{try{{el.volume=globalThis._vcVolume;}}catch(_){{}}}});}})();"
    )
}

pub(crate) fn is_spotify_embed_url(url: &str) -> bool {
    url.starts_with("https://open.spotify.com/embed/")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volume_normalizes_and_clamps_bounds() {
        assert!((normalized_volume(10.0) - 0.1).abs() < 1e-6);
        assert!((normalized_volume(-5.0) - 0.0).abs() < 1e-6);
        assert!((normalized_volume(250.0) - 1.0).abs() < 1e-6);
        assert!((normalized_volume(f64::NAN) - 0.1).abs() < 1e-6);
    }

    #[test]
    fn volume_script_sets_vc_volume_and_patches_idempotently() {
        let js = volume_script(25.0);
        assert!(js.contains("_vcVolume=0.2500"));
        assert!(js.contains("__gvFixSpotifyVolumePatched"));
        assert!(js.contains("Audio.prototype.play"));
        assert!(is_spotify_embed_url(
            "https://open.spotify.com/embed/track/123"
        ));
        assert!(!is_spotify_embed_url("https://example.com/embed/track/123"));
    }
}
