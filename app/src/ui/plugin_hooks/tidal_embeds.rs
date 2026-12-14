//! TidalEmbeds (`src/equicordplugins/tidalEmbeds/index.tsx`, GPL-3.0-or-later):
//! renders interactive TIDAL player frames in place of plain TIDAL link cards.

use crate::plugins::{self, State};

const ID: &str = "TidalEmbeds";

pub(in crate::ui) fn on() -> bool {
    !plugins::bypassed() && plugins::with(|state: &State| state.is_on(ID))
}

/// Returns `(iframe_url, height_px)` when `TidalEmbeds` is active and `embed` targets a TIDAL album or track.
pub(in crate::ui) fn tidal_frame(embed: &dc_state::Embed) -> Option<(String, f32)> {
    if !on() {
        return None;
    }
    let url = embed.url.as_deref()?;
    let parsed = reqwest::Url::parse(url).ok()?;
    let host = parsed.host_str()?;
    if host != "tidal.com" && host != "listen.tidal.com" {
        return None;
    }
    let parts: Vec<&str> = parsed
        .path()
        .split('/')
        .filter(|s| !s.is_empty() && *s != "browse")
        .collect();
    let (kind, id) = match parts.as_slice() {
        [k, id, ..]
            if (*k == "album" || *k == "track") && id.bytes().all(|b| b.is_ascii_digit()) =>
        {
            (*k, *id)
        }
        _ => return None,
    };
    let (route_kind, height) = if kind == "album" {
        ("albums", 300.0)
    } else {
        ("tracks", 100.0)
    };
    Some((
        format!("https://embed.tidal.com/{route_kind}/{id}?disableAnalytics=true"),
        height,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_by_default() {
        assert!(!on());
    }
}
