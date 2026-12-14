//! Snowfall (`src/equicordplugins/snowfall/index.tsx`, GPL-3.0-or-later):
//! renders animated snowflakes over the client viewport without blocking pointer input.

use super::super::Root;
use crate::plugins::snowfall::{SnowField, SnowType};
use crate::plugins::{self, State};
use gpui::{
    AnyElement, AppContext as _, Background, BorderStyle, Bounds, Context, Corners, Edges, Entity,
    Hsla, IntoElement, ParentElement, Render, SharedString, Styled, TextAlign, Window, canvas,
    div, point, px, quad, rgba, size,
};
use std::cell::RefCell;
use std::time::{Duration, Instant};

const ID: &str = "Snowfall";

#[derive(Clone, Copy, Debug)]
struct Cfg {
    snow_type: SnowType,
    max_size: f32,
    speed: f32,
    flakes_per_second: f32,
}

struct HookState {
    field: SnowField,
    last_tick: Instant,
    ticking: bool,
}

impl Default for HookState {
    fn default() -> Self {
        Self {
            field: SnowField::default(),
            last_tick: Instant::now(),
            ticking: false,
        }
    }
}

thread_local! {
    static STATE: RefCell<HookState> = RefCell::new(HookState::default());
}

fn read_values(state: &State) -> Cfg {
    let kind_str = state
        .value(ID, "typeOfSnow")
        .as_str()
        .unwrap_or("text")
        .to_owned();
    let max_size = state.value(ID, "maxSize").as_f64().unwrap_or(30.0) as f32;
    let speed = state.value(ID, "speed").as_f64().unwrap_or(50.0) as f32;
    let flakes_per_second = state.value(ID, "flakesPerSecond").as_f64().unwrap_or(5.0) as f32;
    Cfg {
        snow_type: SnowType::parse(&kind_str),
        max_size,
        speed,
        flakes_per_second,
    }
}

#[cfg_attr(not(test), allow(dead_code))]
fn read_in(state: &State) -> Option<Cfg> {
    state.is_on(ID).then(|| read_values(state))
}

fn read_cached() -> Option<Cfg> {
    if plugins::bypassed() {
        return None;
    }
    thread_local! {
        static CACHE: RefCell<Option<(u64, Option<Cfg>)>> = const { RefCell::new(None) };
    }
    let rev = plugins::revision();
    let cfg = CACHE.with(|cell| {
        let mut guard = cell.borrow_mut();
        if let Some((cached_rev, cfg)) = *guard
            && cached_rev == rev
        {
            return cfg;
        }
        let next = plugins::with(|state| (state.master && state.enabled(ID)).then(|| read_values(state)));
        *guard = Some((rev, next));
        next
    });
    if cfg.is_some() {
        plugins::note(ID);
    }
    cfg
}

pub(in crate::ui) struct SnowfallView;

impl Render for SnowfallView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let Some(cfg) = read_cached() else {
            return div().into_any_element();
        };
        let has_flakes = STATE.with(|c| !c.borrow().field.flakes.is_empty());
        if !has_flakes {
            return div().into_any_element();
        }
        let snow_type = cfg.snow_type;
        canvas(
            |_, _, _| {},
            move |bounds, _, window, cx| {
                let style = window.text_style();
                STATE.with(|c| {
                    let state = c.borrow();
                    for flake in &state.field.flakes {
                        let alpha = (flake.opacity * 255.0).clamp(16.0, 255.0) as u32;
                        let fill = rgba(0xffffff00 | alpha);
                        let origin =
                            point(bounds.origin.x + px(flake.x), bounds.origin.y + px(flake.y));
                        match snow_type {
                            SnowType::Solid => {
                                let diameter = (flake.size * 0.45).max(4.0);
                                window.paint_quad(quad(
                                    Bounds::new(origin, size(px(diameter), px(diameter))),
                                    Corners::all(px(diameter * 0.5)),
                                    Background::from(fill),
                                    Edges::all(px(0.)),
                                    Hsla::transparent_black(),
                                    BorderStyle::Solid,
                                ));
                            }
                            SnowType::Image | SnowType::Text => {
                                let glyph = match snow_type {
                                    SnowType::Image => "✻",
                                    SnowType::Text => flake.glyph,
                                    SnowType::Solid => unreachable!(),
                                };
                                let mut run = style.to_run(glyph.len());
                                run.color = fill.into();
                                let font_size = px(flake.size);
                                let line = window.text_system().shape_line(
                                    SharedString::from(glyph),
                                    font_size,
                                    std::slice::from_ref(&run),
                                    None,
                                );
                                let _ = line.paint(
                                    origin,
                                    font_size,
                                    TextAlign::Left,
                                    None,
                                    window,
                                    cx,
                                );
                            }
                        }
                    }
                });
            },
        )
        .size_full()
        .into_any_element()
    }
}

impl Root {
    fn snowfall_tick_start(&self, view: &Entity<SnowfallView>, cx: &mut Context<Self>) {
        let start = STATE.with(|c| {
            let mut st = c.borrow_mut();
            if st.ticking {
                false
            } else {
                st.ticking = true;
                st.last_tick = Instant::now();
                true
            }
        });
        if !start {
            return;
        }
        let root = cx.weak_entity();
        let view = view.downgrade();
        cx.spawn(async move |_, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(33))
                    .await;
                let Some(cfg) = read_cached() else {
                    STATE.with(|c| {
                        let mut st = c.borrow_mut();
                        st.field.clear();
                        st.ticking = false;
                    });
                    let _ = view.update(cx, |_, cx| cx.notify());
                    break;
                };
                let Ok((focused, vp)) =
                    root.read_with(cx, |this, _| (this.notification_focused, this.viewport))
                else {
                    STATE.with(|c| c.borrow_mut().ticking = false);
                    break;
                };
                if !focused {
                    STATE.with(|c| c.borrow_mut().last_tick = Instant::now());
                    continue;
                }
                STATE.with(|c| {
                    let mut st = c.borrow_mut();
                    let now = Instant::now();
                    let dt = now.duration_since(st.last_tick).as_secs_f32();
                    st.last_tick = now;
                    st.field
                        .tick(dt, vp, cfg.max_size, cfg.speed, cfg.flakes_per_second);
                });
                if view.update(cx, |_, cx| cx.notify()).is_err() {
                    STATE.with(|c| c.borrow_mut().ticking = false);
                    break;
                }
            }
        })
        .detach();
    }

    pub(in crate::ui) fn snowfall_overlay(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if read_cached().is_none() {
            STATE.with(|c| {
                c.borrow_mut().field.clear();
            });
            self.snowfall_view = None;
            return None;
        }
        let view = self
            .snowfall_view
            .get_or_insert_with(|| cx.new(|_| SnowfallView))
            .clone();
        self.snowfall_tick_start(&view, cx);
        Some(
            div()
                .absolute()
                .inset_0()
                .overflow_hidden()
                .child(view)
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
        let cfg = read_in(&state).expect("enabled");
        assert_eq!(cfg.snow_type, SnowType::Text);
        assert_eq!(cfg.max_size, 30.0);
        assert_eq!(cfg.speed, 50.0);
        assert_eq!(cfg.flakes_per_second, 5.0);
    }
}
