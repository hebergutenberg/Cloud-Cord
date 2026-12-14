//! FastDeleteChannels (`src/equicordplugins/fastDeleteChannels/index.tsx`, GPL-3.0-or-later):
//! holds-hotkey trash icon on channel rows to delete channels immediately.

use super::super::tooltip::{Side, Tip};
use super::super::{Root, color, icon};
use crate::net::Request;
use crate::plugins::State;
use crate::plugins::fast_delete_channels::{HeldKeyState, HotkeyRule, hotkey_active};
use dc_state::Id;
use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, Keystroke, Modifiers, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, div, px,
};
use std::cell::RefCell;

const ID: &str = "FastDeleteChannels";

#[derive(Clone, Debug, PartialEq, Eq)]
struct Config {
    key_bind: String,
    req_ctrl: bool,
    req_shift: bool,
    req_alt: bool,
}

#[derive(Default)]
struct HeldKey {
    key: Option<String>,
    ctrl: bool,
    shift: bool,
    alt: bool,
}

thread_local! {
    static HELD: RefCell<HeldKey> = RefCell::new(HeldKey::default());
}

fn read_in(state: &State) -> Option<Config> {
    if !state.is_on(ID) {
        return None;
    }
    Some(Config {
        key_bind: state
            .value(ID, "keyBind")
            .as_str()
            .unwrap_or("KeyZ")
            .to_owned(),
        req_ctrl: state.value(ID, "reqCtrl").as_bool().unwrap_or(true),
        req_shift: state.value(ID, "reqShift").as_bool().unwrap_or(true),
        req_alt: state.value(ID, "reqAlt").as_bool().unwrap_or(false),
    })
}

pub(in crate::ui) fn trash_mode_active() -> bool {
    if crate::plugins::bypassed() {
        return false;
    }
    let Some(cfg) = crate::plugins::with(read_in) else {
        return false;
    };
    HELD.with(|c| {
        let h = c.borrow();
        hotkey_active(
            HeldKeyState {
                key: h.key.as_deref(),
                ctrl: h.ctrl,
                shift: h.shift,
                alt: h.alt,
            },
            HotkeyRule {
                bind: &cfg.key_bind,
                req_ctrl: cfg.req_ctrl,
                req_shift: cfg.req_shift,
                req_alt: cfg.req_alt,
            },
        )
    })
}

impl Root {
    pub(in crate::ui) fn fast_delete_key_down(&self, ks: &Keystroke, cx: &mut Context<Self>) {
        if crate::plugins::bypassed() || crate::plugins::with(read_in).is_none() {
            return;
        }
        let changed = HELD.with(|c| {
            let mut h = c.borrow_mut();
            let k = Some(ks.key.to_owned());
            if h.key == k
                && h.ctrl == ks.modifiers.control
                && h.shift == ks.modifiers.shift
                && h.alt == ks.modifiers.alt
            {
                return false;
            }
            h.key = k;
            h.ctrl = ks.modifiers.control;
            h.shift = ks.modifiers.shift;
            h.alt = ks.modifiers.alt;
            true
        });
        if changed {
            cx.notify();
        }
    }

    pub(in crate::ui) fn fast_delete_key_up(&self, cx: &mut Context<Self>) {
        let had = HELD.with(|c| c.borrow_mut().key.take().is_some());
        if had {
            cx.notify();
        }
    }

    pub(in crate::ui) fn fast_delete_modifiers(&self, m: Modifiers, cx: &mut Context<Self>) {
        let changed = HELD.with(|c| {
            let mut h = c.borrow_mut();
            if h.ctrl == m.control && h.shift == m.shift && h.alt == m.alt {
                return false;
            }
            h.ctrl = m.control;
            h.shift = m.shift;
            h.alt = m.alt;
            if !(m.control || m.shift || m.alt) {
                h.key = None;
            }
            true
        });
        if changed {
            cx.notify();
        }
    }

    pub(in crate::ui) fn fast_delete_channel_button(
        &self,
        channel_id: Id,
        can_manage: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !can_manage || !trash_mode_active() {
            return None;
        }
        let btn = div()
            .id(SharedString::from(format!("fast-del-chan-{channel_id}")))
            .size(px(18.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(4.))
            .cursor_pointer()
            .hover(|s| s.bg(color("--background-feedback-critical")))
            .child(icon("clips_trash", 14., "--text-feedback-critical"))
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.tip = None;
                let _ = this.requests.send(Request::Rest {
                    key: Some(format!("fast-delete-channel:{channel_id}")),
                    method: reqwest::Method::DELETE,
                    route: format!("/channels/{channel_id}"),
                    body: None,
                });
                cx.notify();
            }));
        Some(
            self.with_tip(
                format!("fast-del-tip-{channel_id}"),
                Tip::text("Delete Channel (FastDelete)", Side::Top),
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
    fn off_by_default_and_reads_all_settings() {
        let mut state = State::default();
        assert!(read_in(&state).is_none());
        state.set_enabled(ID, true);
        let cfg = read_in(&state).unwrap();
        assert_eq!(cfg.key_bind, "KeyZ");
        assert!(cfg.req_ctrl);
        assert!(cfg.req_shift);
        assert!(!cfg.req_alt);
    }
}
