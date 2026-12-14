//! ImageFilename (Vencord `src/plugins/imageFilename`, GPL-3.0-or-later):
//! provides hover tooltips with image filenames or full URLs on images and GIFs.

use crate::plugins::State;
use crate::plugins::image_filename::tooltip_for;
use serde_json::Value;

const ID: &str = "ImageFilename";

pub(super) fn tip_in(state: &State, src: &str) -> Option<String> {
    if !state.is_on(ID) {
        return None;
    }
    let show_full_url = state.value(ID, "showFullUrl") == Value::Bool(true);
    tooltip_for(src, show_full_url)
}

/// Returns the filename/URL tooltip for `src` when `ImageFilename` is active.
pub(in crate::ui) fn image_filename_tip(src: &str) -> Option<String> {
    if crate::plugins::bypassed() {
        return None;
    }
    let tip = crate::plugins::with(|state| tip_in(state, src))?;
    crate::plugins::note(ID);
    Some(tip)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn off_state_returns_no_tooltip_and_on_respects_show_full_url() {
        let url = "https://cdn.discordapp.com/attachments/1/2/pic.png?ex=1";
        assert_eq!(tip_in(&State::default(), url), None);

        let mut state = State::default();
        state.set_enabled(ID, true);
        assert_eq!(tip_in(&state, url).as_deref(), Some("pic.png"));
        state.set_value(ID, "showFullUrl", &json!(true));
        assert_eq!(tip_in(&state, url).as_deref(), Some(url));
    }
}
