//! NoMosaic UI hook (`src/plugins/noMosaic`):
//! disables the multi-image mosaic grid layout and optionally keeps videos as click-to-open tiles.

use crate::plugins::State;

const ID: &str = "NoMosaic";

fn no_mosaic_in(state: &State) -> (bool, bool) {
    if !state.is_on(ID) {
        return (false, true);
    }
    let inline = state.value(ID, "inlineVideo").as_bool().unwrap_or(true);
    (true, inline)
}

/// Returns `true` when multi-picture attachments should render individually instead of in the mosaic grid.
pub(in crate::ui) fn disables_mosaic() -> bool {
    !crate::plugins::bypassed() && crate::plugins::with(no_mosaic_in).0
}

/// Returns `false` only when `NoMosaic` is enabled and `inlineVideo` is switched off.
pub(in crate::ui) fn inline_video_enabled() -> bool {
    if crate::plugins::bypassed() {
        return true;
    }
    crate::plugins::with(no_mosaic_in).1
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    #[test]
    fn defaults_keep_mosaic_until_enabled() {
        let mut state = State::default();
        assert_eq!(no_mosaic_in(&state), (false, true));

        state.set_enabled(ID, true);
        assert_eq!(no_mosaic_in(&state), (true, true));

        state.set_value(ID, "inlineVideo", &Value::Bool(false));
        assert_eq!(no_mosaic_in(&state), (true, false));
    }
}
