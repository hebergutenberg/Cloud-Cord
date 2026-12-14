//! MicLoopbackTester (`src/equicordplugins/micLoopbackTester/index.tsx`, GPL-3.0-or-later):
//! puts a loopback button in the user area panel so you can hear your mic anytime, auto-deafening
//! while connected to a voice channel and restoring deafen state on turn-off.

use super::super::Root;
use super::super::tooltip::{Side, Tip};
use super::super::{color, icon};
use crate::plugins::{self, State};
use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, div, px,
};
use std::cell::Cell;

const ID: &str = "MicLoopbackTester";

thread_local! {
    static PANEL_ACTIVE: Cell<bool> = const { Cell::new(false) };
}

pub(in crate::ui) fn on() -> bool {
    !plugins::bypassed() && plugins::with(|state: &State| state.is_on(ID))
}

pub(in crate::ui) fn panel_loopback_active() -> bool {
    PANEL_ACTIVE.with(Cell::get)
}

pub(in crate::ui) fn clear_panel_loopback() {
    PANEL_ACTIVE.with(|c| c.set(false));
}

impl Root {
    pub(in crate::ui) fn mic_loopback_panel_button(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !on() {
            return None;
        }
        let active = self.voice_mic_testing();
        let tint = if active {
            "--text-feedback-positive"
        } else {
            "--text-feedback-critical"
        };
        let tip = if active {
            "Disable Mic Loopback"
        } else {
            "Enable Mic Loopback"
        };
        let btn = div()
            .id("mic-loopback-tester-btn")
            .size(px(32.))
            .rounded(px(8.))
            .cursor_pointer()
            .flex()
            .items_center()
            .justify_center()
            .hover(|s| s.bg(color("--background-mod-subtle")))
            .child(icon("voice_panel_mic", 18., tint))
            .on_click(cx.listener(|this, _, _, cx| {
                this.tip = None;
                let was_testing = this.voice_mic_testing();
                PANEL_ACTIVE.with(|c| c.set(!was_testing));
                this.toggle_mic_test(cx);
                if !this.voice_mic_testing() {
                    PANEL_ACTIVE.with(|c| c.set(false));
                }
                cx.notify();
            }));
        Some(
            self.with_tip(
                "mic-loopback-tester-tip",
                Tip::text(tip, Side::Top),
                btn,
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
    fn off_by_default() {
        assert!(!on());
    }
}
