//! EquicordToolbox (`src/equicordplugins/equicordToolbox/index.tsx`, GPL-3.0-or-later):
//! header-bar toolbox button opening quick plugin actions and live plugin toggles.

use super::super::tooltip::{Side, Tip};
use super::super::{Root, color, editor_style, icon};
use crate::editor::{Editor, EditorEvent};
use crate::plugins::{self, State};
use gpui::{
    AnyElement, Context, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, Subscription, deferred, div, prelude::*, px,
};
use std::cell::RefCell;

const ID: &str = "EquicordToolbox";

#[derive(Default)]
struct ToolboxUi {
    open: bool,
    search: Option<Entity<Editor>>,
    _sub: Option<Subscription>,
}

thread_local! {
    static UI: RefCell<ToolboxUi> = RefCell::new(ToolboxUi::default());
}

fn read_in(state: &State) -> Option<bool> {
    if !state.is_on(ID) {
        return None;
    }
    Some(state.value(ID, "showPluginMenu").as_bool().unwrap_or(true))
}

pub(in crate::ui) fn show_button() -> bool {
    !crate::plugins::bypassed() && crate::plugins::with(read_in).is_some()
}

pub(in crate::ui) fn close() -> bool {
    UI.with(|c| {
        let mut ui = c.borrow_mut();
        if ui.open {
            ui.open = false;
            true
        } else {
            false
        }
    })
}

impl Root {
    pub(in crate::ui) fn equicord_toolbox_button(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !show_button() {
            return None;
        }
        let open = UI.with(|c| c.borrow().open);
        let btn = div()
            .id("equicord-toolbox-btn")
            .size(px(32.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(6.))
            .cursor_pointer()
            .when(open, |s| s.bg(color("--background-mod-subtle")))
            .hover(|s| s.bg(color("--background-mod-subtle")))
            .child(icon(
                "settings_plugins",
                18.,
                if open {
                    "--text-strong"
                } else {
                    "--interactive-icon-default"
                },
            ))
            .on_click(cx.listener(|this, _, _, cx| {
                this.tip = None;
                UI.with(|c| {
                    let mut st = c.borrow_mut();
                    st.open = !st.open;
                });
                cx.notify();
            }));
        Some(
            self.with_tip(
                "equicord-toolbox",
                Tip::text("Plugin Toolbox", Side::Bottom),
                btn,
                cx,
            )
            .into_any_element(),
        )
    }

    pub(in crate::ui) fn equicord_toolbox_popout(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let show_plugins = crate::plugins::with(read_in)?;
        let is_open = UI.with(|c| c.borrow().open);
        if !is_open {
            return None;
        }
        let search_ed = UI.with(|cell| {
            let mut st = cell.borrow_mut();
            if let Some(ed) = st.search.as_ref() {
                return ed.clone();
            }
            let ed = cx.new(|cx| {
                let mut e = Editor::new(editor_style(), cx);
                e.set_single_line(true);
                e.set_placeholder("Filter plugins...".to_owned());
                e
            });
            let sub = cx.subscribe(&ed, |_, _, event: &EditorEvent, cx| {
                if matches!(event, EditorEvent::Edited | EditorEvent::Submit(_)) {
                    cx.notify();
                }
            });
            st._sub = Some(sub);
            st.search = Some(ed.clone());
            ed
        });
        let query = search_ed.read(cx).text().trim().to_lowercase();
        let snapshot = plugins::snapshot();
        let filtered: Vec<&'static plugins::Def> = plugins::DEFS
            .iter()
            .filter(|def| query.is_empty() || def.name.to_lowercase().contains(&query))
            .take(40)
            .collect();

        let action_btn = |id: &'static str, label: &'static str| {
            div()
                .id(id)
                .h(px(28.))
                .px(px(10.))
                .rounded(px(6.))
                .cursor_pointer()
                .flex()
                .items_center()
                .text_size(px(13.))
                .font_weight(FontWeight(500.))
                .text_color(color("--text-default"))
                .hover(|s| s.bg(color("--interactive-background-hover")))
                .child(label)
        };

        let panel = div()
            .id("equicord-toolbox-menu")
            .occlude()
            .w(px(290.))
            .p(px(10.))
            .rounded(px(10.))
            .bg(color("--background-surface-higher"))
            .border_1()
            .border_color(color("--border-subtle"))
            .shadow(vec![super::super::shadow_high()])
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(
                div()
                    .px(px(6.))
                    .text_size(px(12.))
                    .font_weight(FontWeight(700.))
                    .text_color(color("--text-muted"))
                    .child("PLUGIN TOOLBOX"),
            )
            .child(
                action_btn("tb-open-plugins", "Open Plugins Settings").on_click(cx.listener(
                    |this, _, _, cx| {
                        close();
                        this.open_settings_section("Plugins", cx);
                    },
                )),
            )
            .child(
                action_btn(
                    "tb-master-switch",
                    if snapshot.master {
                        "Disable All Plugins"
                    } else {
                        "Enable All Plugins"
                    },
                )
                .on_click(cx.listener(|_, _, _, cx| {
                    plugins::update(|s| s.master = !s.master);
                    cx.notify();
                })),
            )
            .when(plugins::on("CommandPalette"), |this| {
                this.child(
                    action_btn("tb-cmd-palette", "Open Command Palette").on_click(cx.listener(
                        |this, _, window, cx| {
                            close();
                            this.open_command_palette(window, cx);
                        },
                    )),
                )
            })
            .when(plugins::on("KeyboardNavigation"), |this| {
                this.child(
                    action_btn("tb-keyboard-nav", "Open Keyboard Navigation").on_click(cx.listener(
                        |this, _, window, cx| {
                            close();
                            this.keyboard_navigation_open(window, cx);
                        },
                    )),
                )
            })
            .when(super::equi_tweaks::refresh_slash_commands(), |this| {
                this.child(
                    action_btn("tb-refresh-slash", "Refresh Slash Commands").on_click(cx.listener(
                        |this, _, _, cx| {
                            close();
                            if let Some(key) = this.command_index_key() {
                                this.requested.remove(&key);
                            }
                            this.request_command_index();
                            this.show_success_toast("Commands refreshed successfully!".to_owned(), cx);
                        },
                    )),
                )
            })
            .when(plugins::on("RandomVoice"), |this| {
                this.child(
                    action_btn("tb-random-voice", "Join Random Voice Channel").on_click(
                        cx.listener(|this, _, _, cx| {
                            close();
                            this.join_random_voice_channel(cx);
                        }),
                    ),
                )
            })
            .when(plugins::on("Ghosted"), |this| {
                this.child(
                    action_btn("tb-ghosted", "View Ghosted DMs").on_click(cx.listener(
                        |_, _, _, cx| {
                            close();
                            super::ghosted::open_modal();
                            cx.notify();
                        },
                    )),
                )
            })
            .when(show_plugins, |this| {
                this.child(div().h(px(1.)).bg(color("--border-subtle")))
                    .child(
                        div()
                            .px(px(8.))
                            .py(px(5.))
                            .rounded(px(6.))
                            .bg(color("--input-background-default"))
                            .border_1()
                            .border_color(color("--input-border-default"))
                            .child(search_ed),
                    )
                    .child(
                        div()
                            .id("tb-plugin-scroll")
                            .max_h(px(220.))
                            .overflow_y_scroll()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .children(filtered.into_iter().map(|def| {
                                let pid = def.id;
                                let enabled = snapshot.enabled(pid);
                                div()
                                    .id(SharedString::from(format!("tb-plugin-{pid}")))
                                    .h(px(28.))
                                    .px(px(8.))
                                    .rounded(px(6.))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(color("--interactive-background-hover")))
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .on_click(cx.listener(move |_, _, _, cx| {
                                        plugins::update(|s| s.set_enabled(pid, !enabled));
                                        cx.notify();
                                    }))
                                    .child(
                                        div()
                                            .text_size(px(12.))
                                            .text_color(color(if enabled {
                                                "--text-strong"
                                            } else {
                                                "--text-muted"
                                            }))
                                            .truncate()
                                            .child(def.name),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.))
                                            .font_weight(FontWeight(600.))
                                            .text_color(color(if enabled {
                                                "--text-feedback-positive"
                                            } else {
                                                "--text-muted"
                                            }))
                                            .child(if enabled { "ON" } else { "OFF" }),
                                    )
                            })),
                    )
            });

        Some(
            deferred(
                div()
                    .id("equicord-toolbox-overlay")
                    .occlude()
                    .absolute()
                    .inset_0()
                    .on_mouse_down(
                        gpui::MouseButton::Left,
                        cx.listener(|_, _, _, cx| {
                            close();
                            cx.notify();
                        }),
                    )
                    .child(
                        div()
                            .absolute()
                            .top(px(52.))
                            .right(px(56.))
                            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| {
                                cx.stop_propagation()
                            })
                            .child(panel),
                    ),
            )
            .with_priority(6)
            .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_by_default_and_reads_show_plugin_menu() {
        let mut state = State::default();
        assert!(read_in(&state).is_none());
        state.set_enabled(ID, true);
        assert_eq!(read_in(&state), Some(true));
    }
}
