//! MessageLatency UI hook (`app/src/plugins/message_latency.rs`):
//! renders signal-bars badge and latency tooltip in message headers.

use super::super::{
    Root, color,
    tooltip::{Body, Side, Tip},
};
use crate::plugins::State;
use crate::plugins::message_latency::{FillTone, LatencyInfo, Options, compute};
use dc_state::Message;
use gpui::{AnyElement, Context, div, prelude::*, px};

const ID: &str = "MessageLatency";

fn options_in(state: &State) -> Option<Options> {
    if !state.is_on(ID) {
        return None;
    }
    let latency = state.value(ID, "latency");
    let kotlin = state.value(ID, "detectDiscordKotlin");
    let millis = state.value(ID, "showMillis");
    let ignore_self = state.value(ID, "ignoreSelf");
    Some(Options {
        latency_secs: latency.as_f64().unwrap_or(2.0),
        detect_discord_kotlin: kotlin.as_bool().unwrap_or(true),
        show_millis: millis.as_bool().unwrap_or(false),
        ignore_self: ignore_self.as_bool().unwrap_or(false),
    })
}

fn fill_token(tone: FillTone) -> &'static str {
    match tone {
        FillTone::Positive => "--status-positive",
        FillTone::Warning => "--status-warning",
        FillTone::Danger => "--status-danger",
        FillTone::Muted => "--text-muted",
    }
}

pub(in crate::ui) fn info_for(
    message: &Message,
    me_id: Option<dc_state::Id>,
) -> Option<LatencyInfo> {
    if crate::plugins::bypassed() {
        return None;
    }
    let opts = crate::plugins::with(options_in)?;
    compute(
        message.id,
        message.nonce.as_deref(),
        message.author.id,
        me_id,
        message.author.bot,
        &opts,
    )
}

impl Root {
    pub(in crate::ui) fn message_latency_badge(
        &self,
        message: &Message,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let me = self.stores.current_user.as_ref().map(|u| u.id);
        let info = info_for(message, me)?;
        crate::plugins::note(ID);
        let bars = div()
            .ml(px(6.))
            .h(px(14.))
            .flex()
            .items_end()
            .gap(px(1.5))
            .child(
                div()
                    .w(px(2.5))
                    .h(px(4.))
                    .rounded(px(1.))
                    .bg(color(fill_token(info.fill[0]))),
            )
            .child(
                div()
                    .w(px(2.5))
                    .h(px(7.))
                    .rounded(px(1.))
                    .bg(color(fill_token(info.fill[1]))),
            )
            .child(
                div()
                    .w(px(2.5))
                    .h(px(10.))
                    .rounded(px(1.))
                    .bg(color(fill_token(info.fill[2]))),
            );
        Some(
            self.with_tip(
                format!("msg-latency-{}", message.id),
                Tip::body(Body::Text(info.tooltip.into()), Side::Top),
                bars,
                cx,
            )
            .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_state_returns_none() {
        let state = State::default();
        assert!(options_in(&state).is_none());
    }
}
