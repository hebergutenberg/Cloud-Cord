//! CursorBuddy (`src/equicordplugins/cursorBuddy`, GPL-3.0-or-later):
//! renders an animated Oneko cat or roaming horse following the pointer across the window.

use super::super::Root;
use super::super::color;
use super::action_chip;
use crate::plugins::cursor_buddy::{BuddyConfig, BuddyKind, BuddyPose, BuddyState, sprite_svg};
use crate::plugins::{self, State};
use gpui::{
    AnyElement, Context, Image, ImageFormat, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, div, img, px,
};
use std::cell::RefCell;
use std::sync::Arc;
use std::time::Duration;

const ID: &str = "CursorBuddy";

struct HookState {
    buddy: BuddyState,
    pose: BuddyPose,
    ticking: bool,
    cached_svg: Option<(String, Arc<Image>)>,
}

impl Default for HookState {
    fn default() -> Self {
        Self {
            buddy: BuddyState::default(),
            pose: BuddyPose::Idle,
            ticking: false,
            cached_svg: None,
        }
    }
}

thread_local! {
    static STATE: RefCell<HookState> = RefCell::new(HookState::default());
}

fn read_in(state: &State) -> Option<BuddyConfig> {
    if !state.is_on(ID) {
        return None;
    }
    let kind_raw = state
        .value(ID, "buddy")
        .as_str()
        .unwrap_or("oneko")
        .to_owned();
    let speed = state.value(ID, "speed").as_f64().unwrap_or(10.0) as f32;
    let fps = state
        .value(ID, "fps")
        .as_f64()
        .unwrap_or(24.0)
        .clamp(5.0, 60.0) as f32;
    let fur_color = state
        .value(ID, "furColor")
        .as_str()
        .unwrap_or("#FFFFFF")
        .to_owned();
    let outline_color = state
        .value(ID, "outlineColor")
        .as_str()
        .unwrap_or("#000000")
        .to_owned();
    let size = state.value(ID, "size").as_f64().unwrap_or(120.0) as f32;
    let fade = state.value(ID, "fade").as_bool().unwrap_or(true);
    let freeroam = state.value(ID, "freeroam").as_bool().unwrap_or(true);
    let shake = state.value(ID, "shake").as_bool().unwrap_or(false);
    Some(BuddyConfig {
        kind: BuddyKind::parse(&kind_raw),
        speed,
        fps,
        fur_color,
        outline_color,
        horse_size: size,
        fade,
        freeroam,
        shake,
    })
}

pub(in crate::ui) fn on() -> bool {
    !plugins::bypassed() && plugins::with(read_in).is_some()
}

impl Root {
    pub(in crate::ui) fn cursor_buddy_pointer_moved(&self, x: f32, y: f32) {
        if !on() {
            return;
        }
        STATE.with(|c| {
            let mut st = c.borrow_mut();
            st.buddy.target_x = x;
            st.buddy.target_y = y;
        });
    }

    pub(in crate::ui) fn cursor_buddy_start(&self, cx: &mut Context<Self>) {
        if !on() {
            return;
        }
        let start = STATE.with(|c| {
            let mut st = c.borrow_mut();
            if st.ticking {
                false
            } else {
                st.ticking = true;
                true
            }
        });
        if !start {
            return;
        }
        let root = cx.weak_entity();
        cx.spawn(async move |_, cx| {
            loop {
                let delay_ms = plugins::with(read_in)
                    .map_or(42, |cfg| (1000.0 / cfg.fps.max(5.0)).round() as u64);
                cx.background_executor()
                    .timer(Duration::from_millis(delay_ms))
                    .await;
                let keep = root
                    .update(cx, |this, cx| {
                        let Some(cfg) = (!plugins::bypassed())
                            .then(|| plugins::with(read_in))
                            .flatten()
                        else {
                            STATE.with(|c| c.borrow_mut().ticking = false);
                            return false;
                        };
                        let vp = this.viewport;
                        STATE.with(|c| {
                            let mut st = c.borrow_mut();
                            st.pose = st.buddy.advance(&cfg, vp);
                        });
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
                if !keep {
                    break;
                }
            }
        })
        .detach();
    }

    pub(in crate::ui) fn cursor_buddy_overlay(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let cfg = (!plugins::bypassed())
            .then(|| plugins::with(read_in))
            .flatten()?;
        self.cursor_buddy_start(cx);
        let draw_size = if cfg.kind == BuddyKind::Oneko {
            32.0
        } else {
            cfg.horse_size.clamp(32.0, 240.0)
        };
        let (x, y, opacity, image) = STATE.with(|c| {
            let mut st = c.borrow_mut();
            let x = st.buddy.pos_x - draw_size / 2.0 + st.buddy.shake_offset.0;
            let y = st.buddy.pos_y - draw_size / 2.0 + st.buddy.shake_offset.1;
            let op = st.buddy.opacity(&cfg);
            let svg = sprite_svg(&cfg, st.pose);
            let img_arc = if let Some((ref old_svg, ref arc)) = st.cached_svg
                && *old_svg == svg
            {
                arc.clone()
            } else {
                let arc = Arc::new(Image::from_bytes(
                    ImageFormat::Svg,
                    svg.clone().into_bytes(),
                ));
                st.cached_svg = Some((svg, arc.clone()));
                arc
            };
            (x, y, op, img_arc)
        });
        Some(
            div()
                .absolute()
                .inset_0()
                .overflow_hidden()
                .child(
                    div()
                        .absolute()
                        .left(px(x))
                        .top(px(y))
                        .size(px(draw_size))
                        .opacity(opacity)
                        .child(img(image).size(px(draw_size))),
                )
                .into_any_element(),
        )
    }

    pub(in crate::ui) fn cursor_buddy_settings(&self, cx: &mut Context<Self>) -> AnyElement {
        div()
            .flex()
            .flex_wrap()
            .gap(px(8.))
            .child(
                div()
                    .w_full()
                    .text_size(px(12.))
                    .text_color(color("--text-muted"))
                    .child("Quick Oneko Fur Presets:"),
            )
            .child(
                action_chip("cb-fur-classic", "Classic White", false, false).on_click(cx.listener(
                    |_, _, _, cx| {
                        plugins::update(|s| {
                            s.set_value(ID, "furColor", &serde_json::json!("#FFFFFF"));
                            s.set_value(ID, "outlineColor", &serde_json::json!("#000000"));
                        });
                        cx.notify();
                    },
                )),
            )
            .child(
                action_chip("cb-fur-calico", "Calico Orange", false, false).on_click(cx.listener(
                    |_, _, _, cx| {
                        plugins::update(|s| {
                            s.set_value(ID, "furColor", &serde_json::json!("#F5A623"));
                            s.set_value(ID, "outlineColor", &serde_json::json!("#3E2723"));
                        });
                        cx.notify();
                    },
                )),
            )
            .child(
                action_chip("cb-fur-void", "Void Black", false, false).on_click(cx.listener(
                    |_, _, _, cx| {
                        plugins::update(|s| {
                            s.set_value(ID, "furColor", &serde_json::json!("#23272A"));
                            s.set_value(ID, "outlineColor", &serde_json::json!("#AAB2BD"));
                        });
                        cx.notify();
                    },
                )),
            )
            .into_any_element()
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
        let cfg = read_in(&state).expect("enabled");
        assert_eq!(cfg.kind, BuddyKind::Oneko);
        assert_eq!(cfg.speed, 10.0);
        assert_eq!(cfg.fps, 24.0);
        assert_eq!(cfg.fur_color, "#FFFFFF");
        assert_eq!(cfg.outline_color, "#000000");
        assert_eq!(cfg.horse_size, 120.0);
        assert!(cfg.fade);
        assert!(cfg.freeroam);
        assert!(!cfg.shake);
    }
}
