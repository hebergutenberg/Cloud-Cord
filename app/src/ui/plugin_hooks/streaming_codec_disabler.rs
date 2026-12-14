//! StreamingCodecDisabler (Equicord `src/equicordplugins/streamingCodecDisabler`, GPL-3.0-or-later): the video codecs
//! it turns off go into the codec list of a voice/stream connection with `encode: false` (`filterCodecs`). Supports
//! `disableAv1Codec`, `disableH265Codec`, and `disableH264Codec`. Not part of the pinned client.

use crate::plugins::State;
use dc_voice::DisabledCodecs;
use serde_json::Value;

const ID: &str = "StreamingCodecDisabler";

fn disabled_codecs(state: &State) -> DisabledCodecs {
    if !state.is_on(ID) {
        return DisabledCodecs::default();
    }
    let flag = |key: &str| state.value(ID, key) == Value::Bool(true);
    DisabledCodecs {
        av1: flag("disableAv1Codec"),
        h265: flag("disableH265Codec"),
        h264: flag("disableH264Codec"),
    }
}

/// Before each frame: the voice side's codec filter follows the settings (an atomic store; off they are all false).
pub(in crate::ui) fn sync_streaming_codecs() {
    let disabled = if crate::plugins::bypassed() {
        DisabledCodecs::default()
    } else {
        crate::plugins::with(disabled_codecs)
    };
    dc_voice::set_disabled_encode_codecs(disabled);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switches_disable_av1_h265_and_h264_independently() {
        let mut state = State::default();
        assert_eq!(disabled_codecs(&state), DisabledCodecs::default());

        state.set_value(ID, "disableAv1Codec", &Value::Bool(true));
        state.set_value(ID, "disableH265Codec", &Value::Bool(true));
        state.set_value(ID, "disableH264Codec", &Value::Bool(true));
        assert_eq!(
            disabled_codecs(&state),
            DisabledCodecs::default(),
            "plugin disabled must not block any codec"
        );

        state.set_enabled(ID, true);
        assert_eq!(
            disabled_codecs(&state),
            DisabledCodecs {
                av1: true,
                h265: true,
                h264: true,
            }
        );

        state.set_value(ID, "disableH264Codec", &Value::Bool(false));
        assert_eq!(
            disabled_codecs(&state),
            DisabledCodecs {
                av1: true,
                h265: true,
                h264: false,
            }
        );
    }
}
