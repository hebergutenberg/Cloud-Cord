//! VoiceMessagesInBackground (`src/equicordplugins/voiceMessagesInBackground/index.tsx`, GPL-3.0-or-later):
//! keeps voice message playback alive across navigation and draws a synchronized mini player in the header toolbar.

use super::super::{Root, audio_attachment, color, icon, motion};
use crate::plugins::State;
use dc_state::Id;
use dc_voice::voice_player;
use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, div, px,
};
use std::cell::RefCell;

const ID: &str = "VoiceMessagesInBackground";

#[derive(Clone, Debug, Default, PartialEq)]
struct ActiveVoiceNote {
    key: String,
    channel_id: Id,
    guild_id: Option<Id>,
    message_id: Id,
    author: String,
    url: String,
    duration: f64,
}

thread_local! {
    static ACTIVE: RefCell<Option<ActiveVoiceNote>> = const { RefCell::new(None) };
}

pub(in crate::ui) fn on() -> bool {
    !crate::plugins::bypassed() && crate::plugins::with(read_in)
}

fn read_in(state: &State) -> bool {
    state.is_on(ID)
}

pub(in crate::ui) fn record_started(
    key: &str,
    channel_id: Id,
    guild_id: Option<Id>,
    message_id: Id,
    author: String,
    url: String,
    duration: f64,
) {
    if !on() {
        return;
    }
    ACTIVE.with(|cell| {
        *cell.borrow_mut() = Some(ActiveVoiceNote {
            key: key.to_owned(),
            channel_id,
            guild_id,
            message_id,
            author,
            url,
            duration,
        });
    });
}

impl Root {
    pub(in crate::ui) fn voice_messages_background_bar(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !on() {
            return None;
        }
        let info = ACTIVE.with(|c| c.borrow().clone())?;
        let status = voice_player::engine().status();
        if status.key.as_deref() != Some(info.key.as_str()) {
            return None;
        }
        if status.playing {
            motion::keep_animating();
        }
        let dur = if info.duration > 0. {
            info.duration
        } else {
            status.position
        };
        let time_label = format!(
            "{} / {}",
            audio_attachment::clock(status.position.min(dur)),
            audio_attachment::clock(dur)
        );
        let key = info.key.clone();
        let url = info.url.clone();
        let playing = status.playing;

        Some(
            div()
                .id("vmib-mini-player")
                .h(px(28.))
                .px(px(8.))
                .rounded(px(6.))
                .bg(color("--background-mod-subtle"))
                .border_1()
                .border_color(color("--border-subtle"))
                .flex()
                .items_center()
                .gap(px(6.))
                .child(
                    div()
                        .id("vmib-play-pause")
                        .size(px(20.))
                        .rounded(px(4.))
                        .cursor_pointer()
                        .hover(|s| s.bg(color("--background-mod-strong")))
                        .flex()
                        .items_center()
                        .justify_center()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.voice_hub.borrow_mut().toggle(&key, &url, dur);
                            cx.notify();
                        }))
                        .child(icon(
                            if playing { "pause" } else { "play" },
                            14.,
                            "--interactive-icon-default",
                        )),
                )
                .child(
                    div()
                        .id("vmib-jump")
                        .max_w(px(150.))
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.jump_to_message_in(
                                info.guild_id,
                                info.channel_id,
                                info.message_id,
                                true,
                                None,
                            );
                            cx.notify();
                        }))
                        .child(
                            div()
                                .text_size(px(12.))
                                .font_weight(FontWeight(600.))
                                .text_color(color("--text-default"))
                                .truncate()
                                .child(info.author),
                        )
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(color("--text-muted"))
                                .flex_none()
                                .child(time_label),
                        ),
                )
                .child(
                    div()
                        .id("vmib-close")
                        .size(px(18.))
                        .rounded(px(4.))
                        .cursor_pointer()
                        .hover(|s| s.bg(color("--background-mod-strong")))
                        .flex()
                        .items_center()
                        .justify_center()
                        .on_click(cx.listener(|_this, _, _, cx| {
                            voice_player::engine().stop();
                            ACTIVE.with(|c| *c.borrow_mut() = None);
                            cx.notify();
                        }))
                        .child(icon("modal_close", 12., "--interactive-icon-default")),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_state_hides_background_voice_player() {
        let mut state = State::default();
        assert!(!read_in(&state));
        state.set_enabled(ID, true);
        assert!(read_in(&state));
    }
}
