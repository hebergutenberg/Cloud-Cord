//! BlurNSFW (Vencord `src/plugins/blurNsfw`, GPL-3.0-or-later):
//! blurs attachment and embed media in NSFW channels (or all channels) until hovered.

use super::super::Root;
use crate::plugins::State;
use dc_state::Id;
use gpui::{
    AnyElement, InteractiveElement, IntoElement, ParentElement, SharedString, Styled, div, px,
};
use serde_json::Value;

const ID: &str = "BlurNSFW";

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Settings {
    pub blur_amount: f32,
    pub blur_all_channels: bool,
    pub ignored_channels: Vec<String>,
}

pub(super) fn read_in(state: &State) -> Option<Settings> {
    if !state.is_on(ID) {
        return None;
    }
    let blur_amount = state
        .value(ID, "blurAmount")
        .as_f64()
        .unwrap_or(10.)
        .clamp(0., 100.) as f32;
    let blur_all_channels = state.value(ID, "blurAllChannels") == Value::Bool(true);
    let ignored_channels = state
        .value(ID, "ignoredChannels")
        .as_str()
        .unwrap_or_default()
        .split(|c: char| c == ',' || c.is_whitespace())
        .map(str::trim)
        .filter(|entry| !entry.is_empty())
        .map(str::to_owned)
        .collect();
    Some(Settings {
        blur_amount,
        blur_all_channels,
        ignored_channels,
    })
}

pub(super) fn blur_px_for(settings: &Settings, channel_id: Id, is_nsfw: bool) -> Option<f32> {
    if settings.blur_amount <= 0. {
        return None;
    }
    if settings.ignored_channels.contains(&channel_id.to_string()) {
        return None;
    }
    (settings.blur_all_channels || is_nsfw).then_some(settings.blur_amount)
}

impl Root {
    /// Whether `channel_id` (or its parent for threads) is marked NSFW.
    pub(in crate::ui) fn channel_is_nsfw(&self, channel_id: Id) -> bool {
        let Some(guild) = self.stores.guild_of_channel(channel_id) else {
            return false;
        };
        if let Some(ch) = guild.channels.iter().find(|ch| ch.id == channel_id) {
            return ch.nsfw;
        }
        guild
            .threads
            .iter()
            .find(|thread| thread.id == channel_id)
            .and_then(|thread| guild.channels.iter().find(|ch| ch.id == thread.parent_id))
            .is_some_and(|parent| parent.nsfw)
    }

    /// Wraps `inner` with an absolute blur overlay that clears on hover when `BlurNSFW` applies.
    pub(in crate::ui) fn with_blur_nsfw(
        &self,
        inner: AnyElement,
        channel_id: Id,
        key: String,
        radius: f32,
    ) -> AnyElement {
        if crate::plugins::bypassed() {
            return inner;
        }
        let Some(settings) = crate::plugins::with(read_in) else {
            return inner;
        };
        let Some(blur_px) = blur_px_for(&settings, channel_id, self.channel_is_nsfw(channel_id))
        else {
            return inner;
        };
        crate::plugins::note(ID);
        let group: SharedString = format!("blur-nsfw-{key}").into();
        div()
            .relative()
            .group(group.clone())
            .rounded(px(radius))
            .overflow_hidden()
            .child(inner)
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .rounded(px(radius))
                    .backdrop_blur(px(blur_px))
                    .group_hover(group, |style| style.backdrop_blur(px(0.))),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_state_and_channel_filters_behave_as_expected() {
        assert!(read_in(&State::default()).is_none());
        let mut state = State::default();
        state.set_enabled(ID, true);
        let s = read_in(&state).unwrap();
        assert_eq!(s.blur_amount, 10.);
        assert!(!s.blur_all_channels);
        assert_eq!(blur_px_for(&s, 1, false), None);
        assert_eq!(blur_px_for(&s, 1, true), Some(10.));

        state.set_value(ID, "ignoredChannels", &Value::from("1, 2 3"));
        state.set_value(ID, "blurAllChannels", &Value::Bool(true));
        let s = read_in(&state).unwrap();
        assert_eq!(blur_px_for(&s, 2, true), None);
        assert_eq!(blur_px_for(&s, 99, false), Some(10.));
    }
}
