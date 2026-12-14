//! NewPluginsManager (`src/equicordplugins/newPluginsManager/index.tsx`, GPL-3.0-or-later):
//! tracks seen plugins/settings and highlights newly added ones on startup and in Plugins Settings.

use super::super::{Root, color};
use super::plugin_modal;
use crate::plugins::new_plugins_manager::{
    KnownPluginsState, NewPluginsDiff, compute_diff, current_snapshot,
};
use crate::plugins::{self, State};
use gpui::{
    AnyElement, Context, FontWeight, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::*, px,
};
use std::cell::RefCell;

const ID: &str = "NewPluginsManager";
const STORAGE_KEY: &str = "plugin-new-plugins-known";

#[derive(Default)]
struct ManagerUi {
    loaded: bool,
    diff: NewPluginsDiff,
    modal_open: bool,
}

thread_local! {
    static UI: RefCell<ManagerUi> = RefCell::new(ManagerUi::default());
}

fn read_in(state: &State) -> bool {
    state.is_on(ID)
}

pub(in crate::ui) fn on() -> bool {
    !crate::plugins::bypassed() && crate::plugins::with(read_in)
}

fn ensure_computed(ui: &mut ManagerUi) {
    if ui.loaded {
        return;
    }
    ui.loaded = true;
    let current = current_snapshot(plugins::DEFS);
    let known = crate::storage::get(STORAGE_KEY)
        .and_then(|v| serde_json::from_value::<KnownPluginsState>(v).ok());
    match known {
        Some(prev) => {
            ui.diff = compute_diff(&current, &prev);
        }
        None => {
            // Seed baseline on first activation without flooding the user.
            if let Ok(val) = serde_json::to_value(&current) {
                crate::storage::set(STORAGE_KEY, val);
            }
            ui.diff = NewPluginsDiff::default();
        }
    }
}

pub(in crate::ui) fn is_plugin_new(id: &str) -> bool {
    if !on() {
        return false;
    }
    UI.with(|c| {
        let mut ui = c.borrow_mut();
        ensure_computed(&mut ui);
        ui.diff.new_plugins.contains(id)
    })
}

pub(in crate::ui) fn close_modal() -> bool {
    UI.with(|c| {
        let mut ui = c.borrow_mut();
        if ui.modal_open {
            ui.modal_open = false;
            true
        } else {
            false
        }
    })
}

pub(in crate::ui) fn acknowledge_all() {
    let current = current_snapshot(plugins::DEFS);
    if let Ok(val) = serde_json::to_value(&current) {
        crate::storage::set(STORAGE_KEY, val);
    }
    UI.with(|c| {
        let mut ui = c.borrow_mut();
        ui.diff = NewPluginsDiff::default();
        ui.modal_open = false;
    });
}

impl Root {
    pub(in crate::ui) fn new_plugins_manager_on_ready(&self, cx: &mut Context<Self>) {
        if !on() {
            return;
        }
        let open_now = UI.with(|c| {
            let mut ui = c.borrow_mut();
            ensure_computed(&mut ui);
            if !ui.diff.is_empty() {
                ui.modal_open = true;
                true
            } else {
                false
            }
        });
        if open_now {
            cx.notify();
        }
    }

    pub(in crate::ui) fn new_plugins_settings(&self, cx: &mut Context<Self>) -> AnyElement {
        let count = UI.with(|c| {
            let mut ui = c.borrow_mut();
            ensure_computed(&mut ui);
            ui.diff.total_items()
        });
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.))
            .child(
                div()
                    .text_size(px(13.))
                    .text_color(color("--text-muted"))
                    .child(if count == 0 {
                        "All plugins and settings are marked as seen.".to_owned()
                    } else {
                        format!("{count} new plugin/setting update(s) detected.")
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .when(count > 0, |row| {
                        row.child(
                            super::action_chip("npm-review", "Review New", true, false).on_click(
                                cx.listener(|_, _, _, cx| {
                                    UI.with(|c| c.borrow_mut().modal_open = true);
                                    cx.notify();
                                }),
                            ),
                        )
                    })
                    .child(
                        super::action_chip("npm-reset", "Mark All Seen", false, false).on_click(
                            cx.listener(|_, _, _, cx| {
                                acknowledge_all();
                                cx.notify();
                            }),
                        ),
                    ),
            )
            .into_any_element()
    }

    pub(in crate::ui) fn new_plugins_modal(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (open, ids) = UI.with(|c| {
            let mut ui = c.borrow_mut();
            ensure_computed(&mut ui);
            let mut ids: Vec<String> = ui.diff.new_plugins.iter().cloned().collect();
            for k in ui.diff.new_settings.keys() {
                if !ui.diff.new_plugins.contains(k) {
                    ids.push(k.clone());
                }
            }
            (ui.modal_open, ids)
        });
        if !open {
            return None;
        }
        let state = plugins::snapshot();
        let card = plugin_modal::shell("new-plugins-modal", 460.)
            .child(plugin_modal::header(
                format!("New Plugins & Settings ({})", ids.len()),
                Some("New plugins have been added since your last visit.".to_owned()),
                cx.listener(|_, _, _, cx| {
                    close_modal();
                    cx.notify();
                }),
            ))
            .child(
                div().px(px(20.)).pb(px(16.)).child(
                    div()
                        .id("npm-list-scroll")
                        .max_h(px(280.))
                        .overflow_y_scroll()
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .children(ids.into_iter().filter_map(|pid| {
                            let def = plugins::def(&pid)?;
                            let enabled = state.enabled(def.id);
                            let id = def.id;
                            Some(
                                div()
                                    .id(SharedString::from(format!("npm-row-{id}")))
                                    .p(px(10.))
                                    .rounded(px(8.))
                                    .bg(color("--background-base-lower"))
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(8.))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w(px(0.))
                                            .flex()
                                            .flex_col()
                                            .child(
                                                div()
                                                    .text_size(px(14.))
                                                    .font_weight(FontWeight(600.))
                                                    .text_color(color("--text-strong"))
                                                    .child(def.name),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(12.))
                                                    .text_color(color("--text-muted"))
                                                    .truncate()
                                                    .child(def.description),
                                            ),
                                    )
                                    .child(
                                        super::action_chip(
                                            SharedString::from(format!("npm-tog-{id}")),
                                            if enabled { "Enabled" } else { "Enable" },
                                            enabled,
                                            false,
                                        )
                                        .on_click(
                                            cx.listener(move |_, _, _, cx| {
                                                plugins::update(|s| s.set_enabled(id, !enabled));
                                                cx.notify();
                                            }),
                                        ),
                                    ),
                            )
                        })),
                ),
            )
            .child(plugin_modal::footer(vec![plugin_modal::primary_button(
                "npm-continue",
                "Got It",
                cx.listener(|_, _, _, cx| {
                    acknowledge_all();
                    cx.notify();
                }),
            )]));

        Some(plugin_modal::backdrop(
            "new-plugins-backdrop",
            card,
            cx.listener(|_, _, _, cx| {
                close_modal();
                cx.notify();
            }),
        ))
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
