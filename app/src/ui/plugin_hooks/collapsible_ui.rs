//! CollapsibleUI (`src/equicordplugins/collapsibleUi/{index.tsx,settings.ts}`, GPL-3.0-or-later):
//! per-panel collapse toggles and an optional draggable detached user panel.

use super::super::tooltip::{Side, Tip};
use super::super::{Root, color, icon};
use crate::plugins::State;
use crate::plugins::collapsible_ui::{DETACHED_HEIGHT, DETACHED_WIDTH, clamp_detached_position};
use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, MouseButton, ParentElement,
    Pixels, Point, SharedString, StatefulInteractiveElement, Styled, deferred, div, prelude::*, px,
};
use serde_json::{Value, json};
use std::cell::RefCell;

const ID: &str = "CollapsibleUI";

#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::ui) struct Cfg {
    pub detach_user_area: bool,
    pub detached_x: f32,
    pub detached_y: f32,
    pub guild_bar_collapsed: bool,
    pub channel_list_collapsed: bool,
    pub members_list_collapsed: bool,
    pub chat_buttons_collapsed: bool,
    pub title_bar_collapsed: bool,
    pub header_bar_collapsed: bool,
    pub user_area_collapsed: bool,
}

#[derive(Default)]
struct DragState {
    dragging: bool,
    start_mouse: Point<Pixels>,
    start_pos: (f32, f32),
    live_pos: Option<(f32, f32)>,
}

thread_local! {
    static DRAG: RefCell<DragState> = RefCell::new(DragState::default());
}

fn read_in(state: &State) -> Option<Cfg> {
    if !state.is_on(ID) {
        return None;
    }
    let flag = |k: &str| state.value(ID, k) == Value::Bool(true);
    let key = |k: &str| state.value(ID, k);
    Some(Cfg {
        detach_user_area: flag("detachUserArea"),
        detached_x: key("detachedUserAreaX").as_f64().unwrap_or(-1.0) as f32,
        detached_y: key("detachedUserAreaY").as_f64().unwrap_or(-1.0) as f32,
        guild_bar_collapsed: flag("guildBarCollapsed"),
        channel_list_collapsed: flag("channelListCollapsed"),
        members_list_collapsed: flag("membersListCollapsed"),
        chat_buttons_collapsed: flag("chatButtonsCollapsed"),
        title_bar_collapsed: flag("titleBarCollapsed"),
        header_bar_collapsed: flag("headerBarCollapsed"),
        user_area_collapsed: flag("userAreaCollapsed"),
    })
}

pub(in crate::ui) fn config() -> Option<Cfg> {
    if crate::plugins::bypassed() {
        return None;
    }
    let cfg = crate::plugins::with(read_in);
    if cfg.is_some() {
        crate::plugins::note(ID);
    }
    cfg
}

pub(in crate::ui) fn title_bar_collapsed() -> bool {
    config().is_some_and(|c| c.title_bar_collapsed)
}

pub(in crate::ui) fn guild_bar_collapsed() -> bool {
    config().is_some_and(|c| c.guild_bar_collapsed)
}

pub(in crate::ui) fn channel_list_collapsed() -> bool {
    config().is_some_and(|c| c.channel_list_collapsed)
}

pub(in crate::ui) fn members_list_collapsed() -> bool {
    config().is_some_and(|c| c.members_list_collapsed)
}

pub(in crate::ui) fn chat_buttons_collapsed() -> bool {
    config().is_some_and(|c| c.chat_buttons_collapsed)
}

pub(in crate::ui) fn header_bar_collapsed() -> bool {
    config().is_some_and(|c| c.header_bar_collapsed)
}

pub(in crate::ui) fn user_area_detached() -> bool {
    config().is_some_and(|c| c.detach_user_area)
}

pub(in crate::ui) fn user_area_collapsed() -> bool {
    config().is_some_and(|c| c.user_area_collapsed)
}

fn toggle_setting(key: &str) {
    let cur = crate::plugins::with(|s| s.value(ID, key) == Value::Bool(true));
    crate::plugins::update(|s| {
        s.set_value(ID, key, &Value::Bool(!cur));
    });
}

impl Root {
    pub(in crate::ui) fn collapsible_ui_toolbar(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some(cfg) = config() else {
            return Vec::new();
        };
        let mut btn = |id: &'static str,
                       svg_name: &'static str,
                       collapsed: bool,
                       tip_text: &'static str,
                       setting_key: &'static str| {
            let tint = if collapsed {
                "--text-muted"
            } else {
                "--interactive-icon-default"
            };
            let el = div()
                .id(SharedString::from(format!("collapsible-ui-{id}")))
                .size(px(28.))
                .rounded(px(6.))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .when(collapsed, |s| s.bg(color("--background-mod-subtle")))
                .hover(|s| s.bg(color("--background-mod-subtle")))
                .child(icon(svg_name, 16., tint))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.tip = None;
                    toggle_setting(setting_key);
                    cx.notify();
                }));
            self.with_tip(id, Tip::text(tip_text, Side::Bottom), el, cx)
                .into_any_element()
        };
        vec![
            btn(
                "col-rail",
                "plugin_server",
                cfg.guild_bar_collapsed,
                if cfg.guild_bar_collapsed {
                    "Show Server Rail"
                } else {
                    "Hide Server Rail"
                },
                "guildBarCollapsed",
            ),
            btn(
                "col-sidebar",
                "header_hash",
                cfg.channel_list_collapsed,
                if cfg.channel_list_collapsed {
                    "Show Channel List"
                } else {
                    "Hide Channel List"
                },
                "channelListCollapsed",
            ),
            btn(
                "col-members",
                "members",
                cfg.members_list_collapsed,
                if cfg.members_list_collapsed {
                    "Show Members List"
                } else {
                    "Hide Members List"
                },
                "membersListCollapsed",
            ),
            btn(
                "col-user",
                "app_page_user",
                cfg.user_area_collapsed,
                if cfg.user_area_collapsed {
                    "Expand User Area"
                } else {
                    "Collapse User Area"
                },
                "userAreaCollapsed",
            ),
        ]
    }

    pub(in crate::ui) fn collapsible_ui_collapsed_user_bar(
        &self,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .id("collapsible-ui-expand-user-area")
            .occlude()
            .absolute()
            .left(px(8.))
            .bottom(px(8.))
            .w(px(self.user_panel_width()))
            .h(px(28.))
            .px(px(10.))
            .rounded(px(8.))
            .bg(color("--background-base-low"))
            .border_1()
            .border_color(color("--border-subtle"))
            .cursor_pointer()
            .flex()
            .items_center()
            .justify_between()
            .hover(|s| s.bg(color("--background-mod-subtle")))
            .child(
                div()
                    .text_size(px(12.))
                    .font_weight(FontWeight(600.))
                    .text_color(color("--text-muted"))
                    .child("Show User Panel"),
            )
            .child(icon("clips_chevron_up", 14., "--interactive-icon-default"))
            .on_click(cx.listener(|_, _, _, cx| {
                toggle_setting("userAreaCollapsed");
                cx.notify();
            }))
            .into_any_element()
    }

    pub(in crate::ui) fn collapsible_ui_detached_user_area(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let cfg = config().filter(|c| c.detach_user_area)?;
        if cfg.user_area_collapsed {
            return None;
        }
        let (vw, vh) = (self.viewport.0.max(320.0), self.viewport.1.max(240.0));
        let (x, y) = DRAG.with(|c| {
            let live = c.borrow().live_pos;
            match live {
                Some((lx, ly)) => {
                    clamp_detached_position(lx, ly, vw, vh, DETACHED_WIDTH, DETACHED_HEIGHT)
                }
                None => clamp_detached_position(
                    cfg.detached_x,
                    cfg.detached_y,
                    vw,
                    vh,
                    DETACHED_WIDTH,
                    DETACHED_HEIGHT,
                ),
            }
        });
        let user = self.stores.current_user.clone().unwrap_or_default();
        let (av_key, _) = super::super::avatar_source(&user);
        let avatar = self.images.get(&av_key).cloned();
        let muted = self.engine_mute();
        let deafened = self.self_deaf;
        Some(
            deferred(
                div()
                    .id("collapsible-ui-detached-user")
                    .occlude()
                    .absolute()
                    .left(px(x))
                    .top(px(y))
                    .w(px(DETACHED_WIDTH))
                    .rounded(px(10.))
                    .bg(color("--background-surface-high"))
                    .border_1()
                    .border_color(color("--border-subtle"))
                    .shadow(vec![super::super::shadow_high()])
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .id("collapsible-ui-drag-bar")
                            .h(px(18.))
                            .px(px(10.))
                            .border_b_1()
                            .border_color(color("--border-subtle"))
                            .flex()
                            .items_center()
                            .justify_between()
                            .cursor_grab()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |_, ev: &gpui::MouseDownEvent, _, _| {
                                    DRAG.with(|c| {
                                        let mut st = c.borrow_mut();
                                        st.dragging = true;
                                        st.start_mouse = ev.position;
                                        st.start_pos = (x, y);
                                        st.live_pos = Some((x, y));
                                    });
                                }),
                            )
                            .on_mouse_move(cx.listener(
                                move |_, ev: &gpui::MouseMoveEvent, _, cx| {
                                    let moved = DRAG.with(|c| {
                                        let mut st = c.borrow_mut();
                                        if !st.dragging {
                                            return false;
                                        }
                                        let dx: f32 = (ev.position.x - st.start_mouse.x).into();
                                        let dy: f32 = (ev.position.y - st.start_mouse.y).into();
                                        st.live_pos =
                                            Some((st.start_pos.0 + dx, st.start_pos.1 + dy));
                                        true
                                    });
                                    if moved {
                                        cx.notify();
                                    }
                                },
                            ))
                            .on_mouse_up(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    let final_pos = DRAG.with(|c| {
                                        let mut st = c.borrow_mut();
                                        if !st.dragging {
                                            return None;
                                        }
                                        st.dragging = false;
                                        st.live_pos.take()
                                    });
                                    if let Some((fx, fy)) = final_pos {
                                        let (vw, vh) = (
                                            this.viewport.0.max(320.0),
                                            this.viewport.1.max(240.0),
                                        );
                                        let (cx_pos, cy_pos) = clamp_detached_position(
                                            fx,
                                            fy,
                                            vw,
                                            vh,
                                            DETACHED_WIDTH,
                                            DETACHED_HEIGHT,
                                        );
                                        crate::plugins::update(|s| {
                                            s.set_value(
                                                ID,
                                                "detachedUserAreaX",
                                                &json!(cx_pos.round()),
                                            );
                                            s.set_value(
                                                ID,
                                                "detachedUserAreaY",
                                                &json!(cy_pos.round()),
                                            );
                                        });
                                        cx.notify();
                                    }
                                }),
                            )
                            .child(
                                div()
                                    .text_size(px(10.))
                                    .text_color(color("--text-muted"))
                                    .child("User Area (Drag)"),
                            )
                            .child(
                                div()
                                    .id("collapsible-ui-dock-back")
                                    .cursor_pointer()
                                    .text_size(px(10.))
                                    .text_color(color("--text-link"))
                                    .child("Dock")
                                    .on_click(cx.listener(|_, _, _, cx| {
                                        toggle_setting("detachUserArea");
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .px(px(10.))
                            .py(px(8.))
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .when_some(avatar, |row, img_arc| {
                                row.child(gpui::img(img_arc).size(px(28.)).rounded_full())
                            })
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .text_size(px(13.))
                                    .font_weight(FontWeight(600.))
                                    .text_color(color("--text-strong"))
                                    .truncate()
                                    .child(user.display_name().to_owned()),
                            )
                            .child(
                                div()
                                    .id("detached-mute")
                                    .size(px(26.))
                                    .rounded(px(6.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(color("--background-mod-subtle")))
                                    .child(icon(
                                        "clips_mic",
                                        16.,
                                        if muted {
                                            "--icon-voice-muted"
                                        } else {
                                            "--interactive-text-default"
                                        },
                                    ))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.toggle_self_mute(cx);
                                    })),
                            )
                            .child(
                                div()
                                    .id("detached-deafen")
                                    .size(px(26.))
                                    .rounded(px(6.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(color("--background-mod-subtle")))
                                    .child(icon(
                                        if deafened {
                                            "headphones_deafened"
                                        } else {
                                            "headphones"
                                        },
                                        16.,
                                        if deafened {
                                            "--icon-voice-muted"
                                        } else {
                                            "--interactive-text-default"
                                        },
                                    ))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.toggle_self_deaf(cx);
                                    })),
                            ),
                    ),
            )
            .with_priority(5)
            .into_any_element(),
        )
    }

    pub(in crate::ui) fn collapsible_ui_restore_pill(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let cfg = config()?;
        if !cfg.title_bar_collapsed && !cfg.header_bar_collapsed {
            return None;
        }
        Some(
            div()
                .id("collapsible-ui-restore-bars")
                .occlude()
                .absolute()
                .top(px(6.))
                .right(px(8.))
                .px(px(8.))
                .py(px(4.))
                .rounded(px(6.))
                .bg(color("--background-surface-high"))
                .border_1()
                .border_color(color("--border-subtle"))
                .shadow(vec![super::super::shadow_medium()])
                .flex()
                .items_center()
                .gap(px(6.))
                .when(cfg.title_bar_collapsed, |row| {
                    row.child(
                        div()
                            .id("col-restore-titlebar")
                            .cursor_pointer()
                            .text_size(px(11.))
                            .text_color(color("--text-link"))
                            .child("Show Titlebar")
                            .on_click(cx.listener(|_, _, _, cx| {
                                toggle_setting("titleBarCollapsed");
                                cx.notify();
                            })),
                    )
                })
                .when(cfg.header_bar_collapsed, |row| {
                    row.child(
                        div()
                            .id("col-restore-header")
                            .cursor_pointer()
                            .text_size(px(11.))
                            .text_color(color("--text-link"))
                            .child("Show Header")
                            .on_click(cx.listener(|_, _, _, cx| {
                                toggle_setting("headerBarCollapsed");
                                cx.notify();
                            })),
                    )
                })
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_state_returns_none_and_defaults_match() {
        assert!(read_in(&State::default()).is_none());
        let mut s = State::default();
        s.set_enabled(ID, true);
        let cfg = read_in(&s).unwrap();
        assert!(!cfg.detach_user_area);
        assert_eq!(cfg.detached_x, -1.0);
        assert!(!cfg.guild_bar_collapsed);
        assert!(!cfg.title_bar_collapsed);
    }
}
